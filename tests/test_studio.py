# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The Studio without the game: keys, the free camera and the car frame,
against a stand-in camera link."""
import math
import unittest

from gta6lens import geom, studio


class FakeGame:
    cam_pos = (1.0, 2.0, 3.0)
    cam_rot = (0.0, 0.0, 0.0)
    cam_fov = 50.0


class FakeLink:
    lost = False

    def __init__(self, cam=None, vehicle=None):
        self.game = FakeGame()
        self.cam = cam if cam is not None else ((10.0, 20.0, 30.0), geom.q_from_angles(0.0, 0.0, 0.0), 45.0)
        self.vehicle = vehicle
        self.sent = []

    def module_alive(self):
        return True

    def shown_camera(self):
        return self.cam

    def vehicle_frame(self):
        return self.vehicle

    def send_raw(self, space, pos, quat, fov):
        self.sent.append((space, tuple(pos), tuple(quat), fov))
        return True

    def send_pose(self, pose):
        self.sent.append(None)


def close(a, b, eps=1e-6):
    return all(abs(x - y) < eps for x, y in zip(a, b))


class StudioTests(unittest.TestCase):
    def setUp(self):
        self.link = FakeLink()
        self.st = studio.Studio(lambda: self.link)
        self.st._stop.set()                  # drive the ticks by hand
        self.st._thread.join(1.0)

    def fly(self, seconds, step=1 / 60):
        for _ in range(int(round(seconds / step))):
            self.st._fly(step)

    def test_key_takes_the_camera_on_screen(self):
        self.assertTrue(self.st.key())
        shot = self.st.deck.seq.shots[0]
        self.assertEqual(shot.space, "world")
        self.assertTrue(close(shot.keys[0].pos, (10.0, 20.0, 30.0)))
        self.assertEqual(shot.keys[0].fov, 45.0)

    def test_no_link_no_key(self):
        self.link = None
        self.assertFalse(self.st.key())
        self.assertIn("camera mod", self.st.message)

    def test_steer_takes_the_camera_from_the_screen(self):
        self.st.steer((0, 0, 0), (0, 0))
        self.assertIsNone(self.st.free)              # no input, no take-over
        self.st.steer((0, 1, 0), (0, 0))
        self.assertIsNotNone(self.st.free)
        self.assertTrue(close(self.st.free["pos"], (10.0, 20.0, 30.0)))

    def test_forward_at_heading_zero_is_north(self):
        self.st.steer((0, 1, 0), (0, 0))
        self.fly(2.0)
        x, y, z = self.st.free["pos"]
        self.assertGreater(y - 20.0, 5.0)            # ~ 5 m/s for 2 s, less the ease-in
        self.assertAlmostEqual(x, 10.0, places=6)
        self.assertAlmostEqual(z, 30.0, places=6)

    def test_forward_follows_the_heading(self):
        self.st.steer((0, 1, 0), (0, 0))
        self.st.free["yaw"] = math.pi / 2            # counter-clockwise from north: west
        self.fly(1.0)
        x, y, _ = self.st.free["pos"]
        self.assertLess(x, 10.0 - 2.0)
        self.assertAlmostEqual(y, 20.0, places=6)

    def test_right_and_up(self):
        self.st.steer((1, 0, 1), (0, 0))
        self.fly(1.0)
        x, y, z = self.st.free["pos"]
        self.assertGreater(x, 12.0)                  # east at heading zero
        self.assertGreater(z, 31.0)

    def test_boost_and_speed(self):
        self.st.steer((0, 1, 0), (0, 0))
        self.fly(1.0)
        normal = self.st.free["pos"][1] - 20.0
        self.st.free.update(pos=[10.0, 20.0, 30.0], vel=[0.0, 0.0, 0.0])
        self.st.steer((0, 1, 0), (0, 0), boost=True)
        self.fly(1.0)
        self.assertAlmostEqual(self.st.free["pos"][1] - 20.0, normal * studio.BOOST, places=4)

    def test_eases_to_a_stop(self):
        self.st.steer((0, 1, 0), (0, 0))
        self.fly(1.0)
        self.st.steer((0, 0, 0), (0, 0))
        self.fly(1.5)
        self.assertLess(abs(self.st.free["vel"][1]), 0.01)

    def test_look_turns_and_pitch_is_clamped(self):
        self.st.steer((0, 0, 0), (1, 0))
        self.fly(0.5)
        self.assertAlmostEqual(self.st.free["yaw"], -math.radians(studio.TURN[0] * 0.5), places=6)
        self.st.steer((0, 0, 0), (0, 1))
        self.fly(10.0)
        self.assertAlmostEqual(self.st.free["pitch"], math.radians(85), places=6)
        self.st.free_level()
        self.assertEqual(self.st.free["pitch"], 0.0)

    def test_tick_sends_the_free_camera_and_hands_back(self):
        self.st.steer((0, 1, 0), (0, 0))
        self.st._tick()
        space, pos, quat, fov = self.link.sent[-1]
        self.assertEqual((space, fov), ("world", 45.0))
        self.assertTrue(self.st.driving)
        self.st.stop()
        self.st._tick()
        self.assertIsNone(self.link.sent[-1])        # released to the phone or the game
        self.assertFalse(self.st.driving)

    def test_flown_view_becomes_a_key(self):
        self.st.steer((0, 1, 0), (0.5, 0))
        self.fly(1.0)
        self.st._tick()
        _space, pos, quat, fov = self.link.sent[-1]
        self.link.cam = (pos, quat, fov)             # the mod shows what we sent
        self.assertTrue(self.st.key())
        k = self.st.deck.seq.shots[0].keys[0]
        self.assertTrue(close(k.pos, pos))

    def test_go_to_key_and_zoom(self):
        self.st.key()
        self.assertTrue(self.st.free_from_key())
        self.assertTrue(close(self.st.free["pos"], (10.0, 20.0, 30.0)))
        self.st.free_fov(500)
        self.assertEqual(self.st.free["fov"], studio.synth.FOV_LIMITS[1])
        self.assertEqual(self.st.free_info()[3], studio.synth.FOV_LIMITS[1])

    def test_play_takes_the_camera_back(self):
        self.st.key()
        self.st.deck.seek(3.0, 0.0)
        self.st.key()
        self.st.steer((0, 1, 0), (0, 0))
        self.st.play_toggle()
        self.assertIsNone(self.st.free)
        self.assertTrue(self.st.deck.playing)
        self.st.steer((0, 1, 0), (0, 0))          # flying again pauses the deck
        self.assertFalse(self.st.deck.playing)
        self.assertIsNotNone(self.st.free)


class CarFrameTests(unittest.TestCase):
    def frame(self):
        yaw = math.radians(30)
        right, fwd, up = geom.basis_of(0.05, -0.02, yaw)
        return (100.0, -50.0, 12.0), (right, fwd, up)

    def test_round_trip(self):
        frame = self.frame()
        pos = (103.0, -47.5, 13.2)
        quat = geom.q_from_angles(-0.1, 0.0, 1.2)
        lp, lq = studio.to_car(frame, pos, quat)
        wp, wq = studio.to_world(frame, lp, lq)
        self.assertTrue(close(wp, pos, 1e-9))
        self.assertTrue(close(geom.q_rotate(wq, (0, 1, 0)), geom.q_rotate(quat, (0, 1, 0)), 1e-9))

    def test_a_camera_ahead_of_the_car(self):
        origin, (right, fwd, up) = self.frame()
        pos = tuple(o + 4.0 * f for o, f in zip(origin, fwd))
        lp, _ = studio.to_car((origin, (right, fwd, up)), pos, geom.q_from_angles(0, 0, 0))
        self.assertTrue(close(lp, (0.0, 4.0, 0.0), 1e-9))

    def test_key_in_a_car_shot_is_in_car_metres(self):
        link = FakeLink(vehicle=self.frame())
        origin, (right, fwd, up) = self.frame()
        link.cam = (tuple(o + 2.0 * u for o, u in zip(origin, up)), geom.q_from_angles(0, 0, 0), 60.0)
        st = studio.Studio(lambda: link)
        st._stop.set(); st._thread.join(1.0)
        st.new_space = "car"
        self.assertTrue(st.key())
        self.assertTrue(close(st.deck.seq.shots[0].keys[0].pos, (0.0, 0.0, 2.0), 1e-9))

    def test_car_shot_without_a_car(self):
        link = FakeLink()
        st = studio.Studio(lambda: link)
        st._stop.set(); st._thread.join(1.0)
        st.new_space = "car"
        self.assertFalse(st.key())
        self.assertIn("vehicle", st.message)


if __name__ == "__main__":
    unittest.main()
