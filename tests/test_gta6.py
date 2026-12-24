# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA VI pieces: the camera mod's block, the axis and rotation conventions
shared with the mod (mod/src/lib.rs, zrox_rt::math::rotation_of), the FOV
mapping, the loader's output, and the attach flow."""
from __future__ import annotations

import math
import random
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from gta6lens import camlink, carpose, companion, config  # noqa: E402


def rotation_of(right, fwd, up):
    """zrox_rt::math::rotation_of, line for line (what the mod applies)."""
    pitch = math.asin(max(-1.0, min(1.0, fwd[2])))
    if abs(fwd[0]) + abs(fwd[1]) > 1e-4:
        yaw = math.atan2(-fwd[0], fwd[1])
    else:
        s = -math.copysign(1.0, fwd[2])
        yaw = math.atan2(-up[0] * s, up[1] * s)
    roll = math.atan2(-right[2], up[2])
    return pitch, roll, yaw


def close(a, b, tol=1e-6):
    return all(abs(x - y) <= tol for x, y in zip(a, b))


class BlockLayoutTests(unittest.TestCase):
    def test_matches_the_mods_block(self):
        """Every field offset the mod's Rust struct documents (repr C)."""
        src = (ROOT / "mod" / "src" / "lib.rs").read_text(encoding="utf-8")
        self.assertIn('b"G6LCAM01"', src)
        expected = {"heartbeat": 24, "ticks": 32, "state": 40, "game_seq": 48, "game_t": 56,
                    "cam_pos": 64, "cam_rot": 88, "cam_fov": 100, "ped_pos": 104, "veh_pos": 128,
                    "veh_axes": 152, "veh_vel": 188, "veh_addr": 200, "ped_local": 208,
                    "cutscene": 220, "seq": 224, "active": 228, "space": 232, "head": 236,
                    "delay": 240, "fov": 248, "flags": 252, "ring": 256}
        for name, offset in expected.items():
            self.assertEqual(getattr(camlink.Block, name).offset, offset, name)
        self.assertEqual(camlink.ctypes.sizeof(camlink.Block), 1024)
        ring = re.search(r"const RING: usize = (\d+);", src)
        self.assertIsNotNone(ring)
        self.assertEqual(int(ring.group(1)), camlink.RING)


class ConventionTests(unittest.TestCase):
    def test_axis_swap_is_its_own_inverse(self):
        v = (1.5, -2.0, 7.25)
        self.assertEqual(camlink._g(camlink._g(v)), v)

    def test_identity_looks_north_level(self):
        """GTA6Lens's identity (forward +z, up +y) is GTA's identity: north, level."""
        q = camlink.to_game_quat((0.0, 0.0, 0.0, 1.0))
        self.assertTrue(close(q, (0.0, 0.0, 0.0, 1.0)) or close(q, (0.0, 0.0, 0.0, -1.0)))
        r, f, u = camlink.q_axes(q)
        self.assertTrue(close(rotation_of(r, f, u), (0.0, 0.0, 0.0)))

    def test_mod_rotation_round_trips_with_the_apps_euler(self):
        """The camera rotation the mod publishes (cam_rot) read back by the app
        (euler_axes) and turned into a rotation again by the mod (rotation_of)
        is the same rotation."""
        rnd = random.Random(6)
        for _ in range(300):
            pitch = rnd.uniform(-1.4, 1.4)
            roll = rnd.uniform(-math.pi * 0.95, math.pi * 0.95)
            yaw = rnd.uniform(-math.pi, math.pi)
            right, fwd, up = camlink.euler_axes(pitch, roll, yaw)
            p2, r2, y2 = rotation_of(right, fwd, up)
            self.assertAlmostEqual(p2, pitch, places=6)
            self.assertAlmostEqual(r2, roll, places=6)
            self.assertAlmostEqual(math.remainder(y2 - yaw, 2 * math.pi), 0.0, places=6)

    def test_app_quaternion_matches_the_mods_columns(self):
        """A rotation in GTA6Lens's frame keeps its look direction through
        to_game_quat and the mod's q_cols (same formula as camlink.q_axes)."""
        rnd = random.Random(7)
        for _ in range(200):
            q = camlink.q_norm(tuple(rnd.uniform(-1, 1) for _ in range(4)))
            _, u_app, f_app = camlink.q_axes(q)
            r_g, f_g, u_g = camlink.q_axes(camlink.to_game_quat(q))
            self.assertTrue(close(f_g, camlink._g(f_app), 1e-5))
            self.assertTrue(close(u_g, camlink._g(u_app), 1e-5))
            # right-handed in GTA's world: right x forward = up
            cross = (r_g[1] * f_g[2] - r_g[2] * f_g[1], r_g[2] * f_g[0] - r_g[0] * f_g[2],
                     r_g[0] * f_g[1] - r_g[1] * f_g[0])
            self.assertTrue(close(cross, u_g, 1e-5))


class FovTests(unittest.TestCase):
    def test_one_x_is_the_games_own_view(self):
        self.assertAlmostEqual(camlink.game_fov(camlink.FOV_ONE_X_PHONE), camlink.FOV_ONE_X_GAME, places=6)

    def test_zoom_keeps_its_magnification(self):
        """2x on the phone is 2x in the game: tan(fov/2) halves on both."""
        phone_2x = 2 * math.degrees(math.atan(math.tan(math.radians(70) / 2) / 2))
        game = camlink.game_fov(phone_2x)
        self.assertAlmostEqual(math.tan(math.radians(game) / 2),
                               math.tan(math.radians(50) / 2) / 2, places=6)

    def test_limits(self):
        self.assertEqual(camlink.game_fov(1.0), camlink.FOV_LIMITS[0])
        self.assertEqual(camlink.game_fov(170.0), camlink.FOV_LIMITS[1])


class _Run:
    def __init__(self, stdout, code=0):
        self.stdout, self.stderr, self.returncode = stdout, "", code


class LoaderTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.patch = mock.patch.object(config, "data_dir", lambda: Path(self.tmp.name))
        self.patch.start()

    def tearDown(self):
        self.patch.stop()
        self.tmp.cleanup()

    def run_with(self, stdout, code=0):
        with mock.patch.object(subprocess, "run", return_value=_Run(stdout, code)):
            return companion.run_injector(1, Path("g.exe"), Path("m.dll"), Path("i.exe"))

    def test_last_line_decides(self):
        self.assertEqual(self.run_with("linking...\nOK linked at 0x1234\n"), ("OK", "linked at 0x1234"))
        self.assertEqual(self.run_with("BUSY another copy holds the hook\n", 3)[0], "BUSY")
        self.assertEqual(self.run_with("NOGAME not running\n", 2)[0], "NOGAME")

    def test_garbage_is_an_error(self):
        kind, message = self.run_with("", 5)
        self.assertEqual(kind, "ERROR")
        self.assertIn("5", message)
        self.assertEqual(self.run_with("thread panicked\n", 101), ("ERROR", "thread panicked"))

    def test_no_game(self):
        with mock.patch.object(companion.game, "game_pid", return_value=None):
            res = companion.attach()
        self.assertFalse(res.ok)
        self.assertIn("not running", res.message)

    def _attach(self, kind, loaded=False):
        calls = []

        def fake_run(pid, game_file, dll, exe, *settings):
            calls.append(pid)
            return kind, "detail"
        with mock.patch.object(companion.game, "game_pid", return_value=4242), \
                mock.patch.object(companion.game, "game_file", return_value=Path("g.exe")), \
                mock.patch.object(companion, "default_dll_source", return_value=Path(__file__)), \
                mock.patch.object(companion, "injector", return_value=Path(__file__)), \
                mock.patch.object(companion, "reconnect", return_value=None), \
                mock.patch.object(companion, "loaded_this_session", return_value=loaded), \
                mock.patch.object(companion, "mark_loaded"), \
                mock.patch.object(companion, "run_injector", side_effect=fake_run), \
                mock.patch.object(companion.time, "sleep"), \
                mock.patch.object(companion.time, "monotonic", side_effect=[0.0, 0.0, 9.0, 9.0]):
            return companion.attach(), calls

    def test_busy_says_what_to_do(self):
        res, calls = self._attach("BUSY")
        self.assertFalse(res.ok)
        self.assertIn("Another Z-ROX mod", res.message)
        self.assertEqual(calls, [4242])

    def test_never_loads_twice_in_one_game_session(self):
        res, calls = self._attach("OK", loaded=True)
        self.assertEqual(calls, [])
        self.assertFalse(res.ok)
        self.assertIn("story mode", res.message)

    def test_nothing_is_logged_into_the_game_folder(self):
        import tomllib
        path = companion.mod_settings("camera.toml", "GTA6Lens-mod.log")
        own = tomllib.loads(path.read_text(encoding="utf-8"))["vitrainer"]
        self.assertIs(own["log_file"], False)
        self.assertEqual(Path(own["log_path"]), Path(self.tmp.name) / "GTA6Lens-mod.log")

    def test_loaded_then_waits_for_story_mode(self):
        res, calls = self._attach("OK")
        self.assertEqual(calls, [4242])
        self.assertIn("story mode", res.message)


class CarTrackerTests(unittest.TestCase):
    def test_follows_the_current_link(self):
        pose = carpose.CarPose((1.0, 2.0, 3.0), [(1, 0, 0), (0, 1, 0), (0, 0, 1)])
        link = mock.Mock(lost=False)
        link.car_pose.return_value = pose
        link.speed.return_value = 12.5
        link.game.in_vehicle = 1
        link.game.veh_addr = 0x1234
        current = {"link": None}
        t = carpose.CarTracker(lambda: current["link"])
        self.assertIsNone(t.pose())
        self.assertIsNone(t.speed())
        current["link"] = link
        self.assertIs(t.pose(), pose)
        self.assertEqual(t.speed(), 12.5)
        self.assertEqual(t.address(), 0x1234)
        self.assertEqual(t.others(), [])
        link.lost = True
        self.assertIsNone(t.pose())

    def test_pose_from_dict_checks_the_axes(self):
        good = carpose.CarPose((0, 0, 0), [(1, 0, 0), (0, 1, 0), (0, 0, 1)])
        self.assertIsNotNone(carpose.pose_from_dict(good.to_dict()))
        self.assertIsNone(carpose.pose_from_dict({"pos": [0, 0, 0], "axes": [[2, 0, 0]] * 3}))


@unittest.skipUnless(companion.default_dll_source() and companion.injector()
                     and companion.game.game_file(), "needs the built mod and the game file")
class OfflineLinkTests(unittest.TestCase):
    def test_mod_links_with_this_game_build(self):
        ok, message = companion.check_mod()
        self.assertTrue(ok, message)


if __name__ == "__main__":
    unittest.main()
