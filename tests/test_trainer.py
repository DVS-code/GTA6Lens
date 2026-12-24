# SPDX-License-Identifier: GPL-3.0-or-later
"""The bundled trainer: when it is loaded, what it is told, and that the
camera never depends on it."""
import ctypes
import os
import sys
import tempfile
import time
import tomllib
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from gta6lens import camlink, companion, config, core, trainer


class _Proc:
    """A game whose shared block is `bus`, at the second address."""
    bus = None

    def __init__(self, pid):
        pass

    def read_into(self, at, obj, size=None):
        if self.bus is None or at != trainer.BUS_ADDRESSES[1]:
            return False
        ctypes.memmove(ctypes.byref(obj), ctypes.byref(self.bus), ctypes.sizeof(obj))
        return True

    def close(self):
        pass


def bus(name=b"VITrainer", age=0.1, call=1):
    b = trainer._Bus(magic=trainer.BUS_MAGIC, version=1, ready=1)
    b.mods[0].name, b.mods[0].generation, b.mods[0].call = b"gta6lens-cam", 1, 1
    b.mods[0].heartbeat_ms = int(time.perf_counter() * 1000)
    b.mods[3].name, b.mods[3].generation, b.mods[3].call = name, 1, call
    b.mods[3].heartbeat_ms = max(0, int((time.perf_counter() - age) * 1000))
    return b


class TrainerTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        files = self.dir / "companion"
        files.mkdir()
        (files / trainer.DLL_NAME).write_bytes(b"dll")
        (files / trainer.SETTINGS_NAME).write_text('[keys]\nmenu = "F4"\n', encoding="utf-8")
        self.files = files
        self.calls, self.answer = [], ("OK", "loaded")

        def run_injector(*args):
            self.calls.append(args)
            return self.answer
        for target, name, value in (
                (config, "data_dir", lambda: self.dir), (companion, "companion_dir", lambda: files),
                (companion, "injector", lambda: files / "i.exe"), (companion, "run_injector", run_injector),
                (companion, "_pid_alive", lambda pid: True), (camlink, "_Proc", _Proc),
                (trainer.game, "game_pid", lambda: 42), (trainer.game, "game_file", lambda pid=None: Path("C:/g/g.exe"))):
            p = mock.patch.object(target, name, value)
            p.start()
            self.addCleanup(p.stop)
        p = mock.patch.object(_Proc, "bus", None)
        p.start()
        self.addCleanup(p.stop)
        p = mock.patch.dict(os.environ, {"LOCALAPPDATA": str(self.dir / "a \"b\"")})
        p.start()
        self.addCleanup(p.stop)

    def test_the_shared_block_is_laid_out_as_the_mods_have_it(self):
        self.assertEqual(ctypes.sizeof(trainer._Slot), 88)
        self.assertEqual((trainer._Bus.ready.offset, trainer._Bus.mods.offset), (24, 64))

    def test_on_until_switched_off_and_remembered(self):
        self.assertEqual((trainer.enabled(), trainer.state(None)), (True, "on"))
        trainer.set_enabled(False)
        self.assertEqual((trainer.enabled(), trainer.state(42)), (False, "off"))
        trainer.set_enabled(True)
        self.assertTrue(trainer.enabled())

    def test_a_build_without_it(self):
        (self.files / trainer.DLL_NAME).unlink()
        self.assertEqual((trainer.enabled(), trainer.state(42)), (False, "missing"))
        self.assertFalse(trainer.load()[0])
        self.assertEqual(self.calls, [])
        self.assertTrue(trainer.check()[0])

    def test_loads_once_per_game(self):
        self.assertEqual(trainer.load(), (True, ""))
        self.assertEqual(trainer.state(42), "waiting")
        self.assertEqual(trainer.load(), (True, ""))
        self.assertEqual(len(self.calls), 1)
        self.assertFalse(companion.loaded_this_session(42))           # the camera still has to
        companion.mark_loaded(42)
        self.assertTrue(companion.loaded_this_session(42, "trainer"))
        self.assertTrue(companion.loaded_this_session(42))

    def test_what_the_loader_and_the_trainer_are_told(self):
        trainer.load()
        pid, game_file, dll, _, *more = self.calls[0]
        self.assertEqual((pid, dll.name, more[:3]), (42, trainer.DLL_NAME, ["--name", "VITrainer", "--config"]))
        text = Path(more[3]).read_text(encoding="utf-8")
        self.assertIn('menu = "F4"', text)
        own = tomllib.loads(text[text.index("[vitrainer]"):])
        self.assertIs(own["vitrainer"]["log_file"], False)           # none in the game folder
        self.assertEqual(Path(own["vitrainer"]["log_path"]), self.dir / "VITrainer.log")
        self.assertEqual(Path(own["mod"]["render_profile"]).parent.name, "VITrainer")

    def test_leaves_the_players_own_vitrainer_alone(self):
        for name in (b"VITrainer", b"zrox-trainer"):
            _Proc.bus = bus(name)
            self.assertEqual(trainer.state(42), "running")
            self.assertEqual(trainer.load(), (True, ""))
        self.assertEqual(self.calls, [])

    def test_a_stopped_trainer_is_not_running(self):
        for b in (bus(age=9), bus(call=0), bus(b"something-else")):
            _Proc.bus = b
            self.assertFalse(trainer.running(42))

    def orchestrator(self):
        o = core.Orchestrator()
        self.addCleanup(o.director.close)
        o._refresh_companion = lambda: False
        return o

    def test_the_camera_connects_even_if_the_trainer_fails(self):
        self.answer = ("ERROR", "no room")
        o = self.orchestrator()
        with mock.patch.object(companion, "attach", return_value=companion.AttachResult(True, "ready")):
            self.assertEqual(o.attach_companion(), (True, "ready"))
        self.assertIn("no room", o.trainer_status(42)["error"])
        self.assertEqual(o.trainer_status(42)["state"], "on")

    def test_switched_off_the_camera_comes_alone(self):
        trainer.set_enabled(False)
        o = self.orchestrator()
        with mock.patch.object(companion, "attach", return_value=companion.AttachResult(True, "ready")):
            o.attach_companion()
        self.assertEqual(self.calls, [])
        o.set_trainer(True)                                            # into the running game at once
        self.assertEqual(len(self.calls), 1)


@unittest.skipUnless(trainer.available() and companion.injector() and companion.game.game_file(),
                     "needs the built trainer and the game file")
class OfflineLinkTests(unittest.TestCase):
    def test_trainer_links_with_this_game_build(self):
        ok, message = trainer.check()
        self.assertTrue(ok, message)
        self.assertIn("links", message)


if __name__ == "__main__":
    unittest.main()
