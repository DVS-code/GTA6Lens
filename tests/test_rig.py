# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The camera rig (gta6lens/rig.py): the phone's message, Car Views, Freecam,
the lens, the effects, Stabilization, Dynamic Gap Cam and the server's
send loop around it."""
from __future__ import annotations

import json
import math
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from gta6lens import rig, server  # noqa: E402
from gta6lens.shot import Shot  # noqa: E402

DT = 1 / 90


def msg(**kw):
    base = {"look": [0, 0, 0], "pos": [0, 0, 0], "live": True, "mode": "car", "view": "passenger",
            "zoom": 1.0, "lens": 70, "stick": [0, 0, 0], "opts": {}}
    base.update(kw)
    return rig.read_message(base)


def forward(q):
    return rig.q_rotate(q, (0.0, 0.0, 1.0))


class MessageTests(unittest.TestCase):
    def test_odd_values_fall_back(self):
        for bad in ({"zoom": "big"}, {"zoom": float("nan")}, {"look": "up"}, {"pos": [1, "a", None]},
                    {"ev": [3, "explode"]}, {"ev": "x"}, {"lens": None}, {"opts": []}, {"gap": 4},
                    {"stick": [9, -9, float("inf")]}, {"view": "roof"}, {}):
            m = rig.read_message(bad)
            self.assertTrue(0.5 <= m["zoom"] <= 8)
            self.assertTrue(all(-1 <= v <= 1 for v in m["stick"]))
            self.assertIn(m["view"], rig.VIEWS)
            self.assertIn(m["opts"]["smooth"], rig.SMOOTHING)
            self.assertTrue(m["ev"] is None or m["ev"][1] in rig.COMMANDS)
            self.assertTrue(all(math.isfinite(v) for v in m["look"]))

    def test_reads_the_fields(self):
        m = msg(mode="free", view="gap", zoom=2, ev=[7, "save"], gap={"start": 80, "out": 0.4},
                opts={"run": True, "smooth": "cinematic"})
        self.assertTrue(m["free"])
        self.assertEqual(m["view"], "gap")
        self.assertEqual(m["ev"], (7, "save"))
        self.assertEqual(m["gap"], {"start": 80.0, "out": 0.4})
        self.assertTrue(m["opts"]["run"])
        self.assertFalse(m["opts"]["drone"])
        self.assertEqual(m["opts"]["smooth"], "cinematic")


class LookTests(unittest.TestCase):
    def test_phone_directions(self):
        self.assertTrue(all(abs(a - b) < 1e-9 for a, b in zip(forward(rig.phone_look((0, 0, 0))), (0, 0, 1))))
        left = forward(rig.phone_look((0, 30, 0)))          # phone turned left
        self.assertAlmostEqual(left[0], -0.5, places=6)
        up = forward(rig.phone_look((20, 0, 0)))            # phone tilted up
        self.assertAlmostEqual(up[1], math.sin(math.radians(20)), places=6)

    def test_level_horizon_drops_the_tilt(self):
        q = rig.phone_look((0, 0, 25), level=True)
        self.assertTrue(all(abs(a - b) < 1e-9 for a, b in zip(q, (0, 0, 0, 1))))


class LensTests(unittest.TestCase):
    def test_a_real_lens(self):
        self.assertAlmostEqual(rig.lens_fov(1.0, 70), 70.0)
        half = math.tan(math.radians(rig.lens_fov(2.0, 70)) / 2)
        self.assertAlmostEqual(half, math.tan(math.radians(35)) / 2)
        self.assertEqual(rig.lens_fov(100, 70), 10.0)
        self.assertEqual(rig.lens_fov(0.1, 70), 120.0)


class CarViewTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "car-views.json"

    def tearDown(self):
        self.tmp.cleanup()

    def test_mounts_are_where_they_say(self):
        dims, across = (1.9, 1.45, 4.6), 0.76
        m = {v: rig.mount(v, dims, across) for v in rig.VIEWS}
        self.assertEqual(m["driver"], (0.0, 0.0, 0.0))
        self.assertGreater(m["window"][0], m["passenger"][0])          # outside the passenger
        self.assertGreater(m["bumper"][2], 2.0)                        # at the front
        self.assertLess(m["gap"][2], -2.0)                             # behind
        self.assertAlmostEqual(m["gap"][0], across / 2)                # on the centre line
        self.assertLess(m["wheel"][1], m["bumper"][1])                 # lower than the bumper
        other = rig.mount("window", dims, -across)                     # passenger on the left
        self.assertLess(other[0], 0)

    def test_save_survives_a_restart_and_recenter_drops_unsaved_moves(self):
        v = rig.CarViews(self.path)
        v.select("window")
        v.offset = [0.1, 0.2, 0.3]
        self.assertTrue(v.save())
        doc = json.loads(self.path.read_text(encoding="utf-8"))
        self.assertEqual(doc["views"]["window"], [0.1, 0.2, 0.3])
        v.offset = [1.0, 1.0, 1.0]
        v.revert()
        self.assertEqual(v.offset, [0.1, 0.2, 0.3])
        again = rig.CarViews(self.path)
        again.select("window")
        self.assertEqual(again.offset, [0.1, 0.2, 0.3])
        again.select("bumper")
        self.assertEqual(again.offset, [0.0, 0.0, 0.0])

    def test_a_damaged_file_is_ignored(self):
        self.path.write_text("{nope", encoding="utf-8")
        self.assertEqual(rig.CarViews(self.path).saved, {})

    def test_the_stick_walks_where_the_camera_looks(self):
        v = rig.CarViews(None)
        look = rig.phone_look((0, -90, 0))                    # looking right
        t = 0.0
        for _ in range(90):
            t += DT
            v.nudge((0.0, 0.0, 1.0), look, t)                 # stick forward
        self.assertGreater(v.offset[0], 0.4)                  # moved right
        self.assertLess(abs(v.offset[2]), 1e-6)

    def test_gap_stays_on_the_centre_line(self):
        v = rig.CarViews(None)
        v.select("gap")
        t = 0.0
        for _ in range(90):
            t += DT
            v.nudge((1.0, 0.5, 0.0), rig.phone_look((0, 0, 0)), t)
        self.assertEqual(v.offset[0], 0.0)
        self.assertGreater(v.offset[1], 0.1)


class FreecamTests(unittest.TestCase):
    def run_stick(self, stick, seconds=1.0, **kw):
        w, t, vel = rig.Walker(), 0.0, None
        for _ in range(int(seconds * 90)):
            t += DT
            vel = w.step(stick, t, **kw)
        return vel

    def test_speeds(self):
        self.assertAlmostEqual(self.run_stick((0, 0, 1))[2], rig.WALK_SPEED)
        self.assertAlmostEqual(self.run_stick((0, 0, 1), run=True)[2], rig.RUN_SPEED)
        self.assertAlmostEqual(self.run_stick((0, 1, 0))[1], rig.WALK_SPEED * rig.CLIMB_SHARE)
        self.assertLess(self.run_stick((0, 0, 0.3))[2], 0.2 * rig.WALK_SPEED)      # fine near the centre

    def test_gets_up_to_speed_smoothly(self):
        self.assertLess(self.run_stick((0, 0, 1), seconds=0.1)[2], rig.WALK_SPEED * 0.5)
        drone = rig.Walker().step((0, 0, 1), 0.0, drone=True)
        self.assertAlmostEqual(drone[2], rig.DRONE_SPEED)       # the mod adds the drone's glide


class EffectTests(unittest.TestCase):
    def walk(self, mps, seconds=6.0):
        g, t, out = rig.Gait(), 0.0, []
        for _ in range(int(seconds * 90)):
            t += DT
            out.append(g.step((0.0, 0.0, mps), t))
        return out

    @staticmethod
    def steps_per_second(out):
        ys = [o[0][1] for o in out[-4 * 90:]]
        lows = sum(1 for i in range(1, len(ys) - 1) if ys[i] < ys[i - 1] and ys[i] <= ys[i + 1])
        return lows / 4.0

    def test_walking_cadence_is_human(self):
        self.assertTrue(1.6 <= self.steps_per_second(self.walk(1.2)) <= 2.3)
        self.assertTrue(2.4 <= self.steps_per_second(self.walk(rig.WALK_SPEED)) <= 3.2)
        self.assertTrue(2.9 <= self.steps_per_second(self.walk(rig.RUN_SPEED)) <= 3.3)

    def test_walking_is_small_and_smooth_and_stops_gently(self):
        out = self.walk(rig.WALK_SPEED)
        ys = [o[0][1] for o in out]
        self.assertLess(max(ys) - min(ys), 0.045)
        for a, b in zip(out, out[1:]):
            self.assertLess(abs(a[0][1] - b[0][1]), 0.004)
        g, t = rig.Gait(), 0.0
        for _ in range(3 * 90):
            t += DT
            prev = g.step((0, 0, 3.0), t)
        for _ in range(3 * 90):
            t += DT
            o = g.step((0, 0, 0), t)
            self.assertLess(abs(o[0][1] - prev[0][1]), 0.004)
            prev = o
        self.assertEqual(prev, rig.NONE)

    def test_vehicle_motion(self):
        m, t = rig.CarMotion(), 0.0
        rest = (0.0, rig.GRAVITY, 0.0)
        for _ in range(90):
            t += DT
            o = m.step(rest, 0.0, t)
        self.assertTrue(all(abs(v) < 1e-9 for v in o[0] + o[1]))       # parked: still
        for _ in range(30):
            t += DT
            o = m.step((0.0, rig.GRAVITY, -8.0), 0.0, t)              # hard braking
        self.assertGreater(o[0][2], 0)                                 # thrown forward
        self.assertGreater(o[1][0], 0)                                 # dips (+pitch = down)
        for _ in range(5 * 90):
            t += DT
            o = m.step(rest, 0.0, t)
        self.assertTrue(all(abs(v) < 1e-3 for v in o[0] + o[1]))       # settles again

    def test_handheld_eases_in(self):
        h = rig.Handheld()
        self.assertEqual(h.step(0.0), rig.NONE)
        h.level = "subtle"
        first = h.step(DT)
        t = DT
        for _ in range(5 * 90):
            t += DT
            last = h.step(t)
        self.assertLess(max(abs(v) for v in first[1]), max(abs(v) for v in last[1]) + 0.5)
        self.assertLess(max(abs(v) for v in last[1]), 1.5)

    def test_neck_swing(self):
        self.assertTrue(all(abs(v) < 1e-12 for v in rig.neck_swing((0, 0, 0, 1))))
        moved = rig.neck_swing(rig.phone_look((0, 90, 0)))
        self.assertGreater(math.hypot(*moved), 0.1)


class StabilizerTests(unittest.TestCase):
    def test_follows_without_overshoot_and_snaps_on_a_new_space(self):
        s = rig.Stabilizer()
        s.half_life = rig.SMOOTHING["standard"]
        q = (0, 0, 0, 1)
        s.step(("car", 0), (0, 0, 0), q, 0.0)
        t, peak, pos = 0.0, 0.0, None
        for _ in range(2 * 90):
            t += DT
            pos, _ = s.step(("car", 0), (1.0, 0, 0), q, t)
            peak = max(peak, pos[0])
        self.assertAlmostEqual(pos[0], 1.0, places=3)
        self.assertLessEqual(peak, 1.0 + 1e-9)
        snapped, _ = s.step(("world", 0), (5.0, 0, 0), q, t + DT)
        self.assertEqual(snapped, (5.0, 0, 0))


class GapTests(unittest.TestCase):
    def test_the_speed_curve(self):
        f = rig.gap_speed_factor
        self.assertEqual(f(50), 1.0)
        self.assertAlmostEqual(f(200), 0.5)
        self.assertEqual(f(300), 0.3)
        prev = 1.0
        for tenth in range(1000, 2500):
            v = f(tenth / 10)
            self.assertLessEqual(v, prev + 1e-12)
            prev = v

    def test_widens_then_pulls_back(self):
        fov, pull = rig.gap_lens(1.0, 70.0, 4.5)
        self.assertAlmostEqual(fov, 70.0)
        self.assertEqual(pull, 0.0)
        fov, pull = rig.gap_lens(0.3, 70.0, 4.5)
        self.assertAlmostEqual(fov, rig.lens_fov(rig.GAP_WIDEST_ZOOM, 70.0))
        self.assertGreater(pull, 0.0)
        self.assertLessEqual(pull, rig.GAP_MAX_PULL)

    def test_pull_back_goes_along_the_view(self):
        self.assertEqual(rig.pull_back((0.0, 1.0, -3.0), (0, 0, 0, 1), 2.0), (0.0, 1.0, -5.0))

    def test_dynamic_gap_in_the_rig(self):
        r = rig.Rig(None)
        m = msg(view="gap", gap={"start": 100, "out": 0.3})
        parked = r.step(m, 0.0, speed=0.0)
        self.assertAlmostEqual(parked.fov, 70.0)
        t, shot = 0.0, None
        for _ in range(5 * 90):
            t += DT
            shot = r.step(m, t, speed=250 / rig.MPS_TO_MPH)
        self.assertAlmostEqual(r.gap_info["zoom"], 0.3, places=2)
        self.assertEqual(r.gap_info["mph"], 250)
        self.assertLess(shot.pos[2], parked.pos[2] - 1.0)          # backed away from the car
        r.step(msg(view="bumper", gap={"start": 100, "out": 0.3}), t + DT, speed=100)
        self.assertIsNone(r.gap_info)


class RigTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.r = rig.Rig(Path(self.tmp.name) / "car-views.json")

    def tearDown(self):
        self.tmp.cleanup()

    def test_a_command_runs_once(self):
        r = self.r
        r.step(msg(ev=[10, "recenter"]), 0.0)                 # a joining phone's old command
        self.assertEqual(r.restart, 0)
        r.step(msg(ev=[11, "recenter"]), DT)
        r.step(msg(ev=[11, "recenter"]), 2 * DT)
        self.assertEqual(r.restart, 1)

    def test_switching_to_freecam_starts_it_afresh(self):
        r = self.r
        r.step(msg(), 0.0)
        r.step(msg(mode="free", stick=[0, 0, 1]), DT)
        shot = r.step(msg(mode="free", stick=[0, 0, 1]), 2 * DT)
        self.assertEqual(shot.space, "world")
        self.assertEqual(shot.restart, 1)
        self.assertGreater(shot.move[2], 0)

    def test_save_from_the_phone(self):
        r = self.r
        r.step(msg(view="window", ev=[1, "recenter"]), 0.0)
        t = 0.0
        for _ in range(45):
            t += DT
            r.step(msg(view="window", stick=[0, 1, 0]), t)
        r.step(msg(view="window", ev=[2, "save"]), t + DT)
        self.assertTrue(r.saved_ok)
        self.assertGreater(r.views.saved["window"][1], 0.05)

    def test_car_view_shot(self):
        shot = self.r.step(msg(view="driver", opts={"level": True, "steady": True}), 0.0)
        self.assertIsInstance(shot, Shot)
        self.assertEqual(shot.space, "car")
        self.assertTrue(shot.level and shot.steady)
        self.assertEqual(shot.move, (0.0, 0.0, 0.0))

    def test_a_quiet_phone_lets_go_of_the_stick(self):
        r = self.r
        r.step(msg(mode="free"), 0.0)
        shot = r.step(msg(mode="free", stick=[0, 0, 1]), 1.0, fresh=False)
        self.assertEqual(shot.move, (0.0, 0.0, 0.0))


class ServerLoopTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.srv = server.HorizonServer(None, ("127.0.0.1", 8989))
        self.srv.rig = rig.Rig(Path(self.tmp.name) / "car-views.json")
        self.sent = []
        sent = self.sent

        class Link:
            def send_pose(self, shot):
                sent.append(shot)
        self.srv.link = Link()
        self.srv._clients = {object()}

    def tearDown(self):
        self.tmp.cleanup()

    def test_phone_key_reaches_the_synthesizer_once(self):
        keys = []

        class Director:
            driving = False
            armed = True

            def key(self):
                keys.append(1)
        self.srv.director = Director()
        msg = {"look": [0, 0, 0], "mode": "free", "ev": [4, "key"]}
        self.srv._ingest(msg)                # first one seen: a reconnect, not a press
        self.assertEqual(keys, [])
        self.srv._ingest(dict(msg, ev=[5, "key"]))
        self.srv._ingest(dict(msg, ev=[5, "key"]))     # repeated message, same press
        self.assertEqual(keys, [1])

    def test_phone_steps_aside_while_the_studio_drives(self):
        class Director:
            driving = True
            armed = False
        self.srv.director = Director()
        self.srv._ingest({"look": [0, 0, 0], "mode": "car", "view": "gap"})
        self.srv._send_tick()
        self.assertEqual(self.sent, [])

    def test_shots_while_the_phone_talks_then_the_camera_goes_back(self):
        self.srv._ingest({"look": [0, 0, 0], "mode": "car", "view": "gap"})
        self.srv._send_tick()
        self.assertIsInstance(self.sent[-1], Shot)
        self.srv._last_rx = time.time() - 5                    # the phone went quiet
        self.srv._send_tick()
        self.assertIsNone(self.sent[-1])
        self.srv._send_tick()
        self.assertEqual(len(self.sent), 2)                    # handed back once

    def test_says_why_the_camera_waits(self):
        self.assertIsNone(self.srv.camera_wait())                       # phone not driving yet
        self.srv._active_before = True
        self.srv._status = (time.monotonic(), {"mod_state": 2, "mod_reason": "a mission camera is on screen"})
        self.assertIn("mission", self.srv.camera_wait())
        self.srv._status = (time.monotonic(), {"mod_state": 2, "mod_reason": "poses too old"})
        self.assertIsNone(self.srv.camera_wait())                       # a passing hiccup
        self.srv._status = (time.monotonic(), {"mod_state": 1, "mod_reason": "showing"})
        self.assertIsNone(self.srv.camera_wait())

    def test_vehicle_status_is_checked(self):
        self.srv._ingest_status({"seat_across": 9.0, "vehicle_dims": [1, 2], "speed_mps": 12.0,
                                 "accel": [0, 9.8, 0]})
        self.assertIsNone(self.srv._vehicle["seat_across"])
        self.assertIsNone(self.srv._vehicle["dims"])
        self.srv.speed_source = lambda: None
        self.assertEqual(self.srv.speed_mps(), 12.0)
        self.srv._motion = (time.time() - 5, 12.0, (0, 9.8, 0))
        self.assertIsNone(self.srv.speed_mps())


if __name__ == "__main__":
    unittest.main()
