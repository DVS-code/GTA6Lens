# SPDX-License-Identifier: GPL-3.0-or-later
"""The scene: clips, speed curves, transitions, actors, saving."""
import json
import math
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from gta6lens import curves, geom, scene

Q0 = (0.0, 0.0, 0.0, 1.0)


def yaw(deg):
    return geom.q_from_angles(0.0, 0.0, math.radians(deg))


class Places:
    """A car driving north at 20 m/s, turned by `heading`."""
    def __init__(self, heading=0.0):
        self.heading = heading

    def car(self, who, t):
        return scene.frame_of((0.0, 20.0 * t, 0.0), self.heading)

    def point(self, who, t):
        return (0.0, 20.0 * t, 0.0)


def moving(*xs, step=2.0):
    s = scene.Scene()
    c = None
    for i, x in enumerate(xs):
        c, _ = s.add_view((float(x), 0.0, 0.0), Q0, 50.0, clip=c)
    return s, c


def path(s, places=None, rate=240, a=0.0, b=None):
    b = s.duration if b is None else b
    n = int((b - a) * rate)
    return [s.camera(a + i / rate, places or Places()) for i in range(n + 1)]


class CurveTests(unittest.TestCase):
    def test_every_preset_goes_there_and_back(self):
        for name, pts in curves.PRESETS.items():
            w = curves.Warp(pts, 4.0)
            self.assertAlmostEqual(w.material(0.0), 0.0, 6, name)
            self.assertAlmostEqual(w.material(w.length), 4.0, 4, name)
            last = -1.0
            for i in range(101):
                s = w.material(w.length * i / 100)
                self.assertGreater(s, last, name)
                last = s
                self.assertAlmostEqual(w.time(s), w.length * i / 100, 3, name)

    def test_half_speed_lasts_twice_as_long(self):
        self.assertAlmostEqual(curves.Warp(((0, .5), (1, .5)), 3.0).length, 6.0)

    def test_split_curves_last_as_long_as_the_whole(self):
        whole = curves.Warp(curves.PRESETS["Hero"], 5.0)
        a = curves.Warp(curves.part(whole.points, 0.0, 0.45), 5.0 * 0.45)
        b = curves.Warp(curves.part(whole.points, 0.45, 1.0), 5.0 * 0.55)
        self.assertAlmostEqual(a.length + b.length, whole.length, 1)

    def test_shake_is_the_same_every_time_and_small(self):
        for kind in curves.SHAKES:
            for i in range(200):
                (p, y, r), move = curves.shake(kind, 1.0, i / 30)
                self.assertEqual(((p, y, r), move), curves.shake(kind, 1.0, i / 30))
                self.assertLess(max(map(abs, (p, y, r))), math.radians(2.0))
                self.assertLess(max(map(abs, move)), 0.06)


class ClipTests(unittest.TestCase):
    def test_views_make_a_move_through_every_key(self):
        s, c = moving(0, 4, 5)
        self.assertEqual([k.t for k in c.keys], [0.0, 2.0, 4.0])
        self.assertAlmostEqual(s.duration, 4.0)
        for t, x in ((0, 0), (2, 4), (4, 5)):
            self.assertAlmostEqual(s.camera(t, Places()).pos[0], x, 5)

    def test_no_jerk_and_no_overshoot(self):
        s, _ = moving(0, 1, 1.05, 9)
        xs = [p.pos[0] for p in path(s)]
        v = [(b - a) * 240 for a, b in zip(xs, xs[1:])]
        self.assertGreaterEqual(min(v), -1e-6)                       # never backwards
        self.assertLess(max(abs(b - a) for a, b in zip(v, v[1:])), 0.2)
        self.assertLess(abs(v[0]) + abs(v[-1]), 0.1)                 # soft ends

    def test_turning_is_smooth_through_keys(self):
        s = scene.Scene()
        c = None
        for d in (0, 60, 90, 200):
            c, _ = s.add_view((0, 0, 0), yaw(d), 50, clip=c)
        got = [geom.q_angles(p.quat)[2] for p in path(s)]
        v = [geom.wrap(b - a) * 240 for a, b in zip(got, got[1:])]
        self.assertGreater(min(v), -0.02)
        self.assertLess(max(abs(b - a) for a, b in zip(v, v[1:])), 0.05)
        self.assertAlmostEqual(math.degrees(geom.wrap(got[-1])), -160.0, 2)

    def test_stop_line_and_hold(self):
        s, c = moving(0, 4, 8)
        c.keys[1].ease = scene.STOP
        a, b = s.camera(1.99, Places()).pos[0], s.camera(2.01, Places()).pos[0]
        self.assertLess(abs(b - a), 0.01)
        c.keys[0].ease = scene.LINE
        self.assertAlmostEqual(s.camera(0.5, Places()).pos[0], 1.0, 5)
        c.keys[1].ease = scene.HOLD
        self.assertEqual(s.camera(3.9, Places()).pos[0], 4.0)

    def test_split_changes_nothing_on_screen(self):
        for speed in ("Normal", "Bullet"):
            s, c = moving(0, 4, 5, 9)
            c.speed = curves.PRESETS[speed]
            before = path(s, rate=60)
            total = s.duration
            self.assertIsNotNone(s.split(total * 0.4))
            self.assertEqual(len(s.clips), 2)
            self.assertAlmostEqual(s.duration, total, 1)
            if speed == "Normal":
                for p, q in zip(before, path(s, rate=60)):
                    self.assertAlmostEqual(p.pos[0], q.pos[0], 4)

    def test_split_at_an_edge_does_nothing(self):
        s, _ = moving(0, 4)
        self.assertIsNone(s.split(0.05))
        self.assertIsNone(scene.Scene().split(1.0))

    def test_trim_length_and_keys(self):
        s, c = moving(0, 4, 8)
        s.trim(c, left=1.0)
        self.assertAlmostEqual(s.duration, 3.0)
        s.trim(c, right=0.0)
        self.assertAlmostEqual(s.duration, scene.SHORTEST)
        s.trim(c, left=0.0, right=4.0)
        s.set_length(c, 8.0)
        self.assertAlmostEqual(s.duration, 8.0)
        self.assertAlmostEqual(s.camera(4.0, Places()).pos[0], 4.0, 4)
        s.move_key(c, c.keys[-1], 10.0)
        self.assertAlmostEqual(s.duration, 10.0)
        s.remove_key(c, c.keys[0])
        s.remove_key(c, c.keys[0])
        self.assertEqual(len(c.keys), 1)
        s.remove_key(c, c.keys[0])
        self.assertEqual(s.clips, [])
        self.assertIsNone(s.camera(0.0, Places()))

    def test_a_still_lasts_and_can_be_longer(self):
        s, c = moving(3)
        self.assertAlmostEqual(s.duration, scene.STILL)
        s.set_length(c, 7.0)
        self.assertAlmostEqual(s.duration, 7.0)

    def test_even_out(self):
        s, c = moving(0, 1, 10)
        s.even_out(c)
        self.assertAlmostEqual(c.keys[1].t, 0.4, 1)

    def test_rides_on_a_car_and_looks_at_things(self):
        s = scene.Scene()
        c, _ = s.add_view((-1.0, 2.0, 1.0), Q0, 50, space="car")
        p = s.camera(1.0, Places())
        self.assertEqual((p.space, p.pos), ("car", (-1.0, 2.0, 1.0)))
        c.space, c.look, c.look_up = "world", scene.PLAYER, 0.0
        for t in (0.0, 1.0, 2.5):
            p = s.camera(t, Places())
            fwd = geom.q_cols(p.quat)[1]
            want = tuple(b - a for a, b in zip(p.pos, (0.0, 20.0 * t, 0.0)))
            self.assertAlmostEqual(geom.dot(fwd, want), geom.length(want), 4)


class TransitionTests(unittest.TestCase):
    def two(self, kind, space="world"):
        s = scene.Scene()
        s.add_view((0, 0, 1), Q0, 50)
        c, _ = s.add_view((10, 0, 3) if space == "world" else (0, -5, 2), yaw(90), 30, space=space)
        s.set_transition(c, kind)
        return s, c

    def test_smooth_transitions_have_no_jump(self):
        for kind in (scene.GLIDE, scene.WHIP, scene.ZOOM):
            for space in ("world", "car"):
                s, _ = self.two(kind, space)
                pts = []
                for p in path(s, rate=480, a=1.5, b=4.5):
                    if p.space == "car":
                        i = len(pts)
                        p.pos, p.quat = scene.to_world(Places().car(0, 1.5 + i / 480), p.pos, p.quat)
                    pts.append(p)
                hop = max(math.dist(a.pos, b.pos) for a, b in zip(pts, pts[1:]))
                self.assertLess(hop, 1.6, (kind, space))
                self.assertLess(max(abs(a.fov - b.fov) for a, b in zip(pts, pts[1:])), 1.5)

    def test_a_cut_is_a_cut(self):
        s, _ = self.two(scene.CUT)
        self.assertEqual(s.camera(2.999, Places()).pos, (0, 0, 1))
        self.assertEqual(s.camera(3.001, Places()).pos, (10, 0, 3))

    def test_fades_and_first_clip(self):
        s, c = self.two(scene.FADE)
        self.assertEqual(s.fades(), [(3.0, 0.8)])
        self.assertAlmostEqual(s.darkness(3.0), 1.0)
        self.assertEqual(s.darkness(2.0), 0.0)
        s.move_clip(c, 0)
        self.assertEqual((s.clips[0], c.into), (c, scene.CUT))
        s.set_transition(c, scene.GLIDE)
        self.assertEqual(c.into, scene.CUT)

    def test_longer_than_its_clips(self):
        s, c = self.two(scene.GLIDE)
        s.set_transition(c, scene.GLIDE, 5.0)
        s.trim(c, right=0.5)
        self.assertAlmostEqual(s.transition_time(1), 0.5)
        path(s)


class ActorTests(unittest.TestCase):
    def test_marks_move_an_actor_and_face_its_way(self):
        s, _ = moving(0, 0, 0)
        a = s.add_actor("prop", "00c44082e1acf4e7", "Aircon", (0, 0, 0), 0.0)
        s.mark_actor(a, 2.0, (4, 0, 0), 1.0)
        got = s.cast(1.0)[0]
        self.assertTrue(got.moving)
        self.assertAlmostEqual(got.pos[0], 2.0, 4)
        self.assertGreater(got.vel[0], 2.0)
        self.assertFalse(s.cast(3.5)[0].moving)

    def test_a_recorded_drive_plays_back(self):
        s, _ = moving(0, 0, 0)
        a = s.add_actor("vehicle", "0000000000000001", "Car", (0, 0, 0), 0.0)
        a.path = [[i / 20, 0.0, i / 2, 0.0, 3.1 if i % 2 else -3.1] for i in range(41)]
        a.path_at = 0.5
        p = s.cast(1.5)[0]
        self.assertAlmostEqual(p.pos[1], 10.0, 4)
        self.assertAlmostEqual(p.vel[1], 10.0, 4)
        self.assertGreater(abs(p.heading), 3.0)                       # the short way round
        self.assertEqual(s.cast(0.0)[0].pos, (0.0, 0.0, 0.0))

    def test_slow_motion_slows_the_actors_too(self):
        s, c = moving(0, 0, 0)
        a = s.add_actor("vehicle", "01", "Car", (0, 0, 0), 0.0)
        a.path = [[float(i), 0.0, 10.0 * i, 0.0, 0.0] for i in range(20)]
        c.speed = ((0, .5), (1, .5))
        s.world.slow_game = True
        s.touch()
        self.assertAlmostEqual(s.duration, 8.0)
        self.assertAlmostEqual(s.game_speed(3.0), 0.5)
        self.assertAlmostEqual(s.cast(6.0)[0].pos[1], 30.0, 1)

    def test_acts_and_when_it_is_there(self):
        s, _ = moving(0, 0, 0)
        a = s.add_actor("ped", "02", "Ana", (0, 0, 0), 0.0)
        a.acts = [scene.Act(1.0, "Wave", 1, 2), scene.Act(3.0, "Sit", 3, 4)]
        a.start, a.end = 0.5, 3.5
        self.assertEqual(s.cast(0.2), [])
        self.assertEqual([s.cast(t)[0].act_index for t in (0.6, 1.5, 3.2)], [0, 1, 2])
        self.assertEqual(s.cast(3.9), [])

    def test_removing_an_actor_lets_go_of_it(self):
        s, c = moving(0, 1)
        a = s.add_actor("vehicle", "01", "Car", (0, 0, 0), 0.0)
        c.look, c.space, c.car = a.id, "car", a.id
        s.remove_actor(a)
        self.assertEqual((c.look, c.car), (None, scene.PLAYER_CAR))


class SaveTests(unittest.TestCase):
    def full(self):
        s, c = moving(0, 4, 5)
        c.speed, c.shake, c.look = curves.PRESETS["Hero"], "Handheld", scene.PLAYER
        s.set_transition(s.split(2.0), scene.GLIDE)
        a = s.add_actor("ped", "02", "Ana", (1, 2, 3), 0.5)
        a.acts.append(scene.Act(0.0, "Wave", 1, 2))
        s.world.clock, s.world.slow_game = 720, True
        return s

    def test_there_and_back(self):
        s = self.full()
        doc = json.loads(json.dumps(s.to_dict()))
        t = scene.Scene.from_dict(doc)
        self.assertEqual(json.loads(json.dumps(t.to_dict())), doc)
        for p, q in zip(path(s, rate=20), path(t, rate=20)):
            for x, y in zip(p.pos, q.pos):
                self.assertAlmostEqual(x, y, 6)
        self.assertNotIn(t.new_id(), [c.id for c in t.clips] + [a.id for a in t.actors])

    def test_refuses_what_it_cannot_read(self):
        good = json.loads(json.dumps(self.full().to_dict()))
        for change in ({"format": "x"}, {"version": 9}):
            with self.assertRaises(ValueError):
                scene.Scene.from_dict({**good, **change})
        good["clips"][0]["keys"][0]["pos"] = [float("nan"), 0, 0]
        with self.assertRaises(ValueError):
            scene.Scene.from_dict(good)

    def test_names(self):
        self.assertEqual(scene.safe_name('a<b>:"/x'), "abx")
        for bad in ("", "..", "CON"):
            self.assertEqual(scene.safe_name(bad), "Untitled")


if __name__ == "__main__":
    unittest.main()
