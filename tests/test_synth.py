# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
import json
import math
import tempfile
import unittest
from pathlib import Path

from gta6lens import geom, synth


def q_yaw(deg):
    return geom.q_from_angles(0.0, 0.0, math.radians(deg))


class GeomTests(unittest.TestCase):
    def test_angles_round_trip(self):
        for p, r, y in [(0.1, 0.0, 0.5), (-0.4, 0.2, -2.9), (0.0, -0.3, 3.0)]:
            got = geom.q_angles(geom.q_from_angles(p, r, y))
            for a, b in zip(got, (p, r, y)):
                self.assertAlmostEqual(geom.wrap(a - b), 0.0, places=5)

    def test_yaw_zero_faces_north(self):
        right, fwd, up = geom.q_cols(q_yaw(0))
        self.assertAlmostEqual(fwd[1], 1.0)
        right, fwd, up = geom.q_cols(q_yaw(90))      # counter-clockwise: west
        self.assertAlmostEqual(fwd[0], -1.0)

    def test_squad_ends_on_keys(self):
        a, b = q_yaw(0), q_yaw(80)
        s1 = geom.squad_inner(a, a, b)
        s2 = geom.squad_inner(a, b, b)
        self.assertAlmostEqual(abs(geom.dot(geom.squad(a, b, s1, s2, 0.0), a)), 1.0, places=6)
        self.assertAlmostEqual(abs(geom.dot(geom.squad(a, b, s1, s2, 1.0), b)), 1.0, places=6)


def three_key_deck():
    d = synth.Deck()
    d.add_key((0, 0, 10), q_yaw(0), 50.0)
    d.add_key((30, 0, 10), q_yaw(45), 40.0)
    d.add_key((30, 30, 12), q_yaw(90), 60.0)
    return d


class SequenceTests(unittest.TestCase):
    def test_three_presses_make_one_shot(self):
        d = three_key_deck()
        self.assertEqual(len(d.seq.shots), 1)
        shot = d.seq.shots[0]
        self.assertEqual([k.t for k in shot.keys], [0.0, 3.0, 6.0])
        self.assertAlmostEqual(d.seq.duration, 6.0)
        self.assertAlmostEqual(d.playhead, 9.0)        # ready for a fourth key

    def test_passes_through_keys(self):
        d = three_key_deck()
        for k in d.seq.shots[0].keys:
            p = d.seq.sample(k.t)
            for a, b in zip(p.pos, k.pos):
                self.assertAlmostEqual(a, b, places=6)
            self.assertAlmostEqual(abs(geom.dot(p.quat, k.quat)), 1.0, places=5)
            self.assertAlmostEqual(p.fov, k.fov, places=5)

    def test_holds_before_and_after(self):
        d = three_key_deck()
        d.seq.shots[0].tail = 2.0
        self.assertAlmostEqual(d.seq.duration, 8.0)
        self.assertEqual(d.seq.sample(7.5).pos, d.seq.shots[0].keys[-1].pos)

    def test_speed_carries_through_a_key(self):
        d = three_key_deck()
        s = d.seq
        eps = 1e-3

        def vel(t):
            a, b = s.sample(t - eps).pos, s.sample(t + eps).pos
            return [(y - x) / (2 * eps) for x, y in zip(a, b)]
        before = [(y - x) / eps for x, y in zip(s.sample(3.0 - eps).pos, s.sample(3.0).pos)]
        after = [(y - x) / eps for x, y in zip(s.sample(3.0).pos, s.sample(3.0 + eps).pos)]
        for x, y in zip(before, after):
            self.assertAlmostEqual(x, y, delta=0.05)
        # eased in and out: at rest at the ends
        self.assertLess(geom.length(vel(0.001 + eps)), 0.5)
        self.assertGreater(geom.length(vel(3.0)), 3.0)

    def test_linear_and_hold(self):
        d = three_key_deck()
        d.update_key(0, 0, ease="linear")
        mid = d.seq.sample(1.5).pos
        self.assertAlmostEqual(mid[0], 15.0, places=6)
        d.update_key(0, 1, ease="hold")
        self.assertEqual(d.seq.sample(5.9).pos, d.seq.shots[0].keys[1].pos)

    def test_loop_and_end(self):
        d = three_key_deck()
        d.stop()
        d.play(100.0)
        self.assertTrue(d.engaged)
        self.assertAlmostEqual(d.time(102.0), 2.0)
        self.assertTrue(d.tick(107.0))                 # reached the end, holds the last frame
        self.assertFalse(d.playing)
        self.assertTrue(d.engaged)
        d.set_loop(True)
        d.play(200.0)                                  # from the start again
        self.assertAlmostEqual(d.time(207.0), 1.0)
        d.stop()
        self.assertFalse(d.engaged)

    def test_undo_redo(self):
        d = three_key_deck()
        d.delete_selected()
        self.assertEqual(len(d.seq.shots[0].keys), 2)
        d.undo()
        self.assertEqual(len(d.seq.shots[0].keys), 3)
        d.redo()
        self.assertEqual(len(d.seq.shots[0].keys), 2)

    def test_new_shot_takes_next_key(self):
        d = three_key_deck()
        at = d.add_shot("car")
        self.assertEqual(at, 1)
        self.assertEqual(d.space_for_key(), "car")
        d.add_key((0.5, 2.0, 1.0), q_yaw(0), 50.0)
        self.assertEqual(len(d.seq.shots), 2)
        self.assertEqual(len(d.seq.shots[1].keys), 1)
        self.assertEqual(d.seq.sample(d.seq.shot_start(1)).space, "car")

    def test_drag_key_and_length(self):
        d = three_key_deck()
        d.move_key(0, 2, 8.0)
        self.assertAlmostEqual(d.seq.duration, 8.0)
        d.set_length(0, 2.0)                           # never shorter than the last key
        self.assertAlmostEqual(d.seq.duration, 8.0)
        d.set_length(0, 10.0)
        self.assertAlmostEqual(d.seq.shots[0].tail, 2.0)

    def test_file_round_trip(self):
        d = three_key_deck()
        d.seq.name = "Pier / pan?"
        d.seq.loop = True
        with tempfile.TemporaryDirectory() as tmp:
            path = synth.save(d.seq, Path(tmp))
            self.assertNotIn("/", path.name.replace(".json", ""))
            back = synth.load(path)
            self.assertEqual(back.to_dict(), d.seq.to_dict())
            self.assertEqual(synth.list_saved(Path(tmp)), [path.stem])

    def test_rejects_junk(self):
        with self.assertRaises(ValueError):
            synth.Sequence.from_dict({"format": "something else"})
        s = synth.Sequence.from_dict({"format": "gta6lens-sequence", "shots": [
            {"space": "moon", "keys": [{"t": "x", "pos": [1, 2, 3], "quat": [0, 0, 0, 2], "fov": 999}]}]})
        self.assertEqual(s.shots[0].space, "world")
        self.assertEqual(s.shots[0].keys[0].fov, synth.FOV_LIMITS[1])
        self.assertAlmostEqual(s.shots[0].keys[0].quat[3], 1.0)
        json.dumps(s.to_dict())


if __name__ == "__main__":
    unittest.main()
