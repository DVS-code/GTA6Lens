# SPDX-License-Identifier: GPL-3.0-or-later
"""Larp-More-Better: its launcher is never the game, its lmb.toml names the
game folder, and Launch game plays through it."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from gta6lens import game


class LmbTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = Path(self.tmp.name)
        self.game = t / "GTA6"
        self.game.mkdir()
        (self.game / game.GAME_EXE).write_bytes(b"")
        self.lmb = t / "games" / "LarpMoreBetter-0.8.0"
        (self.lmb / "bin").mkdir(parents=True)
        (self.lmb / "bin" / "larp.exe").write_bytes(b"")
        (self.lmb / game.LMB_LAUNCHER).write_bytes(b"")
        (self.lmb / "lmb.toml").write_text(f"[meta]\ngame_dir = {json.dumps(str(self.game))}\n", encoding="utf-8")
        self.settings = t / "game.json"
        for name, value in (("_settings_file", lambda: self.settings),
                            ("COMMON_FOLDERS", (t / "games",))):
            p = mock.patch.object(game, name, value)
            p.start()
            self.addCleanup(p.stop)
        self.addCleanup(self.tmp.cleanup)

    def test_the_launcher_is_not_the_game(self):
        for name in ("larp.exe", "larp-znver5.exe", "Darner.exe", "vodka.exe"):
            self.assertTrue(game._is_runner(name), name)
        for name in ("larp-launcher.exe", "vodka-launcher.exe", "explorer.exe", "GTA6Lens.exe"):
            self.assertFalse(game._is_runner(name), name)
        with mock.patch.object(game, "_processes", return_value=[(10, "larp-launcher.exe"), (11, "larp.exe")]):
            self.assertEqual(game.game_pid(), 11)
        with mock.patch.object(game, "_processes", return_value=[(10, "larp-launcher.exe")]):
            self.assertIsNone(game.game_pid())

    def test_folder_from_the_running_game(self):
        exe = str(self.lmb / "bin" / "larp.exe")
        with mock.patch.object(game, "image_path", return_value=exe):
            self.assertEqual(game.game_folder(11), self.game)
        doc = json.loads(self.settings.read_text(encoding="utf-8"))
        self.assertEqual(doc["folder"], str(self.game))
        self.assertEqual(doc["launcher"], str(self.lmb / game.LMB_LAUNCHER))

    def test_folder_before_the_game_ever_ran(self):
        with mock.patch.object(game, "game_pid", return_value=None):
            self.assertEqual(game.game_folder(), self.game)

    def test_launch_plays_through_it(self):
        with mock.patch.object(game, "is_running", return_value=False), \
                mock.patch.object(game.subprocess, "Popen") as popen:
            self.assertTrue(game.launch())
        self.assertEqual(popen.call_args[0][0], [str(self.lmb / game.LMB_LAUNCHER), "--play"])

    def test_a_folder_not_set_up_is_left_alone(self):
        (self.lmb / "lmb.toml").write_text("[meta]\nsetup_done = false\n", encoding="utf-8")
        self.assertIsNone(game.lmb_launcher())


if __name__ == "__main__":
    unittest.main()
