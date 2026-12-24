# SPDX-License-Identifier: GPL-3.0-or-later
"""The director against a stand-in for the game: keys, playing, flying,
drives, undo, and what the camera mod is told."""
import math
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent), str(HERE)]
from fakegame import FakeGame
from gta6lens import camlink, director, geom, rig, scene


class DirectorTests(unittest.TestCase):
    def setUp(self):
        self.game = FakeGame()
        self.game.refresh()
        self.tmp = tempfile.TemporaryDirectory()
        p = mock.patch.object(scene, "folder", lambda: Path(self.tmp.name))
        p.start()
        with mock.patch("threading.Thread.start"):
            self.d = director.Director(lambda: self.game.link, autosave=False)
        self.d.in_game = True
        self.addCleanup(self.tmp.cleanup)
        self.addCleanup(self.game.close)
        self.addCleanup(p.stop)
        self.now = time.perf_counter()
        # the director's clock is the test's, however fast the test runs
        clock = mock.patch.object(director, "time", mock.Mock(perf_counter=lambda: self.now, monotonic=time.monotonic))
        clock.start()
        self.addCleanup(clock.stop)

    def run_for(self, seconds, hz=90, each=None):
        for _ in range(round(seconds * hz)):
            self.now += 1 / hz
            self.game.refresh()
            self.d.tick(self.now)
            if each:
                each()

    def look_from(self, x, y=0.0, z=1.0, yaw=0.0, fov=50.0):
        v = self.game.view
        v.pos[:], v.rot[:], v.fov = (x, y, z), (0.0, 0.0, yaw), fov

    def three_keys(self):
        for x in (0.0, 5.0, 10.0):
            self.look_from(x)
            self.assertTrue(self.d.key())

    def test_new_things_dont_land_in_each_other(self):
        self.game.drive((0.0, 5.0, 0.5))
        self.game.refresh()
        self.look_from(0.0)
        for kind in ("ped", "vehicle", "prop", "vehicle", "ped"):
            self.assertIsNotNone(self.d.add_actor(kind, "11" * 8, kind))
        room = [(a.marks[0].pos, director.ROOM[a.kind]) for a in self.d.scene.actors]
        room.append((tuple(self.game.block.veh_pos), director.ROOM["vehicle"]))
        for n, (p, r) in enumerate(room):
            for q, s in room[:n]:
                self.assertGreater(math.dist(p[:2], q[:2]), r + s - 1e-6)
        self.assertLess(max(math.dist(p[:2], room[0][0][:2]) for p, _ in room), 16)

    def test_pressing_k_builds_one_move(self):
        self.three_keys()
        s = self.d.scene
        self.assertEqual(len(s.clips), 1)
        self.assertEqual([k.pos[0] for k in s.clips[0].keys], [0.0, 5.0, 10.0])
        self.assertAlmostEqual(s.duration, 4.0)
        self.assertAlmostEqual(self.d.playhead, 4.0)

    def test_k_in_the_middle_goes_in_between(self):
        self.three_keys()
        self.d.seek(1.0)
        self.look_from(2.0, y=3.0)
        self.d.key()
        self.assertEqual([k.t for k in self.d.scene.clips[0].keys], [0.0, 1.0, 2.0, 4.0])
        self.look_from(7.0)
        self.d.key()                                           # on a key: that one changes
        self.assertEqual(len(self.d.scene.clips[0].keys), 4)
        self.assertEqual(self.d.scene.clips[0].keys[1].pos[0], 7.0)

    def test_plays_to_the_end_once(self):
        self.three_keys()
        ends = []
        self.d.on_end = lambda: ends.append(1)
        self.d.play()
        xs = []
        self.run_for(4.3, each=lambda: xs.append(self.game.camera()[1][0]))
        self.assertEqual(ends, [1])
        self.assertFalse(self.d.playing)
        self.assertAlmostEqual(xs[-1], 10.0, 3)
        self.assertLess(max(abs(b - a) for a, b in zip(xs, xs[1:])), 0.06)
        self.assertTrue(self.d.driving)                         # the last view stays
        self.assertTrue(self.game.head.flags & camlink.H_HIDE_HUD)
        self.d.release()
        self.run_for(0.05)
        self.assertIsNone(self.game.camera())
        self.assertFalse(self.d.driving)

    def test_loop(self):
        self.three_keys()
        self.d.loop = True
        self.d.play()
        self.run_for(5.0)
        self.assertTrue(self.d.playing)
        self.assertAlmostEqual(self.d.playhead, 1.0, 1)

    def test_a_cut_does_not_blend(self):
        self.look_from(0.0)
        self.d.new_shot()
        self.look_from(50.0)
        self.d.new_shot()
        self.d.seek(2.9)
        self.d.play()
        b = self.game.block
        self.run_for(0.05)
        while self.game.camera()[1][0] < 25:
            self.run_for(1 / 90)
        near = [b.ring[(b.head - i) % 16] for i in range(3)]
        self.assertEqual([round(s.pos[0]) for s in near], [50, 0, 0])
        self.assertLess(near[0].t - near[1].t, 1e-4)

    def test_flying_ramps_up_and_keeps_the_view(self):
        self.look_from(3.0, y=4.0, yaw=math.pi / 2)              # facing west
        self.d.speed, self.d.ramp = 10.0, 1.0
        self.d.steer((0, 1, 0))
        self.assertAlmostEqual(self.d.free["pos"][0], 3.0)
        self.run_for(0.4)
        early = -self.d.free["vel"][0]
        self.run_for(1.2)
        full = -self.d.free["vel"][0]
        self.assertAlmostEqual(full, 10.0, 1)
        self.assertLess(early, full * 0.75)
        self.d.steer((0, 0, 0))
        self.run_for(1.5)
        self.assertLess(geom.length(self.d.free["vel"]), 0.02)
        x = self.d.free["pos"][0]
        self.d.key()
        self.assertAlmostEqual(self.d.scene.clips[0].keys[0].pos[0], x, 5)

    def test_flying_away_never_jumps_back(self):
        self.three_keys()
        self.d.seek(2.0)
        self.run_for(0.1)
        self.d.look(10, 0)
        self.run_for(0.3)
        self.assertAlmostEqual(self.game.camera()[1][0], 5.0, 3)
        self.assertAlmostEqual(math.degrees(self.d.free["yaw"]), -10.0, 1)
        self.assertAlmostEqual(self.d.scene.duration, 4.0)

    def test_mounts_fit_the_car(self):
        eye = camlink.DEFAULT_EYE
        for name in director.SEATS:                                       # where the phone has them
            pos, quat, _ = director.mount_view(name, None, eye)
            want = tuple(a + b for a, b in zip(eye, rig.mount(name.lower(), rig.DEFAULT_DIMS, -2 * eye[0])))
            self.assertEqual(tuple(round(v, 6) for v in pos), tuple(round(v, 6) for v in (want[0], want[2], want[1])))
        for box in ((-0.95, -2.3, -0.65, 0.95, 2.3, 0.8), (-1.3, -6.0, -1.0, 1.3, 5.0, 2.4)):
            out = lambda p: any(v < a or v > b for v, a, b in zip(p, box[:3], box[3:]))
            for name in director.MOUNTS:
                pos, quat, _ = director.mount_view(name, box)
                if name not in ("Bonnet", "Face"):
                    self.assertTrue(out(pos), (name, pos))                # never inside the body
                fwd = geom.q_cols(quat)[1]
                if name in ("Lead", "Face", "Wheel"):
                    self.assertLess(fwd[1], -0.95, name)
                elif name == "Side":
                    self.assertLess(pos[0] * fwd[0], 0)
                else:
                    self.assertGreater(fwd[1], 0.95, name)
        self.assertEqual(director.mount_view("Roof", (0,) * 6), director.mount_view("Roof"))

    def test_a_mounted_shot_rides_on_the_car(self):
        self.assertIsNone(self.d.mount_shot("Bumper"))
        self.assertIn("car", self.d.message)
        self.game.drive((100, 200, 5), heading=1.0)
        self.game.refresh()
        c = self.d.mount_shot("Bumper")
        self.assertEqual(c.space, "car")
        self.run_for(0.1)
        self.assertEqual(self.game.camera()[0], camlink.SPACE_CAR)

    def test_moves(self):
        target = (0.0, 10.0, 1.0)
        for name in director.MOVES:
            keys = director.camera_move(name, (0.0, 0.0, 1.5), scene.look_at((0, 0, 1.5), target), 50.0, target)
            self.assertEqual(keys[0][0], 0.0)
            self.assertAlmostEqual(keys[-1][0], director.MOVES[name])
            for _, p, q, fov in keys:
                self.assertTrue(5 <= fov <= 110)
                self.assertGreater(math.dist(p, target), 1.0, name)
                if not name.startswith("Slide"):
                    to = tuple(b - a for a, b in zip(p, target))
                    self.assertGreater(geom.dot(geom.q_cols(q)[1], to) / geom.length(to), 0.99, name)

    def test_the_cast_is_sent_and_taken_away(self):
        self.look_from(0)
        self.d.key()
        self.assertIsNotNone(self.d.add_actor("prop", "00c44082e1acf4e7", "Aircon"))
        self.run_for(0.05)
        self.assertEqual((self.game.head.count, self.game.wants[0].kind), (1, 1))
        self.assertEqual(self.game.wants[0].model, 0x00c44082e1acf4e7)
        self.assertGreater(self.game.head.beat, 0)
        self.d.in_game = False
        self.run_for(0.05)
        self.assertEqual(self.game.head.count, 0)

    def test_a_drive_is_recorded_and_replayed(self):
        self.game.state.veh_model, self.game.state.veh_config = 0xABC, 7
        self.game.drive((0, 0, 0))
        self.run_for(0.05)
        self.assertTrue(self.d.start_take())
        t = [0.0]

        def drive():
            t[0] += 1 / 90
            self.game.drive((0, 12 * t[0], 0), 0.0, (0, 12, 0))
        self.run_for(2.0, each=drive)
        a = self.d.stop_take()
        self.assertEqual((a.kind, a.model, a.config[0]), ("vehicle", f"{0xABC:016x}", 7))
        self.assertAlmostEqual(a.path[-1][2], 24.0, delta=0.8)
        self.assertEqual(self.d.playhead, 0.0)
        self.look_from(0)
        self.d.key()
        self.d.seek(0)
        self.d.play()
        self.run_for(1.0)
        w = self.game.wants[0]
        self.assertAlmostEqual(w.pos[1], 12.0, 0)
        self.assertAlmostEqual(w.vel[1], 12.0, 0)
        self.assertTrue(w.flags & camlink.W_MOVING)

    def test_getting_out_ends_the_drive(self):
        self.game.state.veh_model = 1
        self.game.drive((0, 0, 0))
        self.run_for(0.05)
        self.d.start_take()
        self.run_for(1.0)
        self.game.block.in_vehicle = 0
        self.run_for(0.1)
        self.assertIsNone(self.d.take)
        self.assertEqual(len(self.d.scene.actors), 1)

    def test_slow_motion_reaches_the_game(self):
        self.three_keys()
        with self.d.edit() as s:
            s.world.slow_game = True
            s.clips[0].speed = ((0, .5), (1, .5))
        self.d.seek(1.0)
        self.d.play()
        self.run_for(0.1)
        self.assertAlmostEqual(self.game.head.time_scale, 0.5, 3)
        self.d.pause()
        self.run_for(0.05)
        self.assertLess(self.game.head.time_scale, 0)

    def test_undo_redo_and_dragging(self):
        self.three_keys()
        self.assertTrue(self.d.undo())
        self.assertEqual(len(self.d.scene.clips[0].keys), 2)
        self.assertTrue(self.d.redo())
        n = len(self.d._undo)
        for i in range(20):
            with self.d.edit("length") as s:
                s.set_length(s.clips[0], 5 + i)
        self.assertEqual(len(self.d._undo), n + 1)
        self.d.undo()
        self.assertAlmostEqual(self.d.scene.duration, 4.0)
        while self.d.undo():
            pass
        self.assertEqual(self.d.scene.clips, [])
        self.run_for(0.05)

    def test_save_open_new(self):
        self.three_keys()
        path = self.d.save("My / film")
        self.assertEqual(path.name, "My  film.json")
        self.d.new()
        self.assertEqual(self.d.scene.duration, 0)
        self.assertTrue(self.d.open(path))
        self.assertAlmostEqual(self.d.scene.duration, 4.0)
        path.write_text("{", encoding="utf-8")
        self.assertFalse(self.d.open(path))
        self.assertAlmostEqual(self.d.scene.duration, 4.0)       # still the open one

    def test_without_the_game(self):
        self.game.link.lost = True
        self.assertFalse(self.d.key())
        self.assertFalse(self.d.fly())
        self.assertIsNone(self.d.add_actor("prop", "1", "x"))
        self.assertFalse(self.d.start_take())
        self.run_for(0.1)

    def test_an_older_mod_still_shows_the_camera(self):
        self.game.block.version = 2
        self.game.refresh()
        self.three_keys()
        self.d.seek(1.0)
        self.run_for(0.05)
        self.assertIsNotNone(self.game.camera())
        self.assertEqual(self.game.head.count, 0)


if __name__ == "__main__":
    unittest.main()
