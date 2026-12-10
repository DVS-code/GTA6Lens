# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
import math
import tempfile
import unittest
from pathlib import Path

from gta6lens import geom, studio, takes

CAR, DRIVER, PLAYER_MODEL, PED = 0x1111, 0x2222, 0x3333, 0x4444


def ent(key, kind, model, pos, vel=(0.0, 0.0, 0.0), yaw=0.0, **kw):
    d = {"key": key, "kind": kind, "motion": 0, "flags": 0, "model": model, "driver": 0, "ride": 0,
         "pos": pos, "rot": (0.0, 0.0, yaw), "vel": vel}
    d.update(kw)
    return d


def scene(frame, t, ents, clock=12 * 3600):
    return {"frame": frame, "t": t, "clock": clock, "ents": ents,
            "shown": ((0.0, 0.0, 0.0), (0.0, 0.0, 0.0), 50.0)}


def drive_take(seconds=2.0, speed=10.0):
    """The player driving north at `speed`, a parked car with a driver, a walker
    who leaves after the first second."""
    rec = takes.Recorder("Drive")
    car_key = 5 | 1 << 31
    n = int(seconds * 10) + 1
    for i in range(n):
        t = 100.0 + i * 0.1
        y = speed * (t - 100.0)
        ents = [ent(7, 1, PLAYER_MODEL, (0.0, y, 1.0), (0.0, speed, 0.0), motion=4, ride=car_key),
                ent(car_key, 3, CAR, (0.0, y, 0.5), (0.0, speed, 0.0), flags=1),
                ent(9 | 1 << 31, 3, CAR, (5.0, 20.0, 0.5), driver=DRIVER, yaw=3.0)]
        if t < 101.0:
            ents.append(ent(12, 2, PED, (-3.0, 1.5 * (t - 100.0), 1.0), (0.0, 1.5, 0.0), motion=1))
        rec.add_frame(scene(i + 1, t, ents, clock=12 * 3600 + i))
        rec.add_camera(t, ((1.0, y, 2.0), geom.q_from_angles(0.0, 0.0, 0.0), 50.0))
    return rec.finish()


class TakeTests(unittest.TestCase):
    def test_records_actors_and_rides(self):
        tk = drive_take()
        self.assertAlmostEqual(tk.duration, 2.0, places=6)
        self.assertEqual(tk.counts(), {"player": 1, "ped": 1, "vehicle": 2})
        player = next(a for a in tk.actors if a.kind == "player")
        mine = next(a for a in tk.actors if a.player_car)
        self.assertEqual(player.rows[0][5], mine.id)
        walker = next(a for a in tk.actors if a.kind == "ped")
        self.assertEqual(len(walker.rows), 10)           # left after the first second

    def test_same_frame_is_not_recorded_twice(self):
        rec = takes.Recorder()
        s = scene(1, 5.0, [ent(1, 1, PLAYER_MODEL, (0, 0, 0))])
        self.assertTrue(rec.add_frame(s))
        self.assertFalse(rec.add_frame(s))

    def test_key_reused_by_another_model_is_a_new_actor(self):
        rec = takes.Recorder()
        rec.add_frame(scene(1, 0.0, [ent(4, 2, PED, (0, 0, 0))]))
        rec.add_frame(scene(2, 0.1, [ent(4, 2, PED + 1, (0, 0, 0))]))
        self.assertEqual(len(rec.finish().actors), 2)

    def test_targets_follow_the_path(self):
        tk = drive_take()
        tg = tk.targets_at(0.55)
        me = next(e for e in tg if e["kind"] == 1)
        car = next(e for e in tg if e["flags"] & takes.F_PLAYER_CAR)
        self.assertAlmostEqual(me["pos"][1], 5.5, places=4)
        self.assertAlmostEqual(car["vel"][1], 10.0, places=4)
        self.assertEqual(me["ride"], car["key"])
        self.assertTrue(car["key"] & 1 << 31)
        parked = next(e for e in tg if e["driver"] == DRIVER)
        self.assertAlmostEqual(parked["rot"][2], 3.0, places=5)
        self.assertEqual(len([e for e in tk.targets_at(1.5) if e["kind"] == 2]), 0)
        self.assertEqual(tk.clock_at(0.55), 12 * 3600 + 5)

    def test_angles_blend_the_short_way(self):
        rec = takes.Recorder()
        rec.add_frame(scene(1, 0.0, [ent(1, 1, PLAYER_MODEL, (0, 0, 0), yaw=3.0)]))
        rec.add_frame(scene(2, 0.1, [ent(1, 1, PLAYER_MODEL, (0, 0, 0), yaw=-3.0)]))
        yaw = rec.finish().targets_at(0.05)[0]["rot"][2]
        self.assertGreater(abs(yaw), 3.0)

    def test_camera_track(self):
        tk = drive_take()
        pos, quat, fov = tk.camera_at(1.05)
        self.assertAlmostEqual(pos[1], 10.5, places=4)
        self.assertEqual(fov, 50.0)

    def test_file_round_trip(self):
        tk = drive_take()
        with tempfile.TemporaryDirectory() as tmp:
            path = takes.save(tk, Path(tmp))
            self.assertTrue(path.name.endswith(".g6take"))
            back = takes.load(path)
            self.assertEqual(takes.list_saved(Path(tmp)), ["Drive"])
            self.assertEqual(takes.unique_name("Drive", Path(tmp)), "Drive 2")
        self.assertEqual(back.counts(), tk.counts())
        a, b = tk.targets_at(0.73), back.targets_at(0.73)
        for x, y in zip(sorted(a, key=lambda e: e["key"]), sorted(b, key=lambda e: e["key"])):
            for i in range(3):
                self.assertAlmostEqual(x["pos"][i], y["pos"][i], places=2)
            self.assertEqual(x["model"], y["model"])

    def test_rejects_bad_files(self):
        with self.assertRaises(ValueError):
            takes.Take.from_dict({"format": "nope"})
        d = drive_take().to_dict()
        d["actors"][0]["start"] = 999
        with self.assertRaises(ValueError):
            takes.Take.from_dict(d)
        d = drive_take().to_dict()
        d["actors"][0]["rows"][0] = [1, 2]
        with self.assertRaises(ValueError):
            takes.Take.from_dict(d)


class CarFrameTests(unittest.TestCase):
    def test_round_trip(self):
        right, fwd, up = geom.basis_of(0.05, -0.1, 1.2)
        frame = ((100.0, -50.0, 20.0), (right, fwd, up))
        pos, quat = (103.0, -48.0, 21.5), geom.q_from_angles(-0.2, 0.0, 2.0)
        local, lq = studio.to_car(frame, pos, quat)
        back, bq = studio.to_world(frame, local, lq)
        for a, b in zip(pos, back):
            self.assertAlmostEqual(a, b, places=6)
        self.assertAlmostEqual(abs(geom.dot(quat, bq)), 1.0, places=6)

    def test_straight_ahead_of_an_unturned_car(self):
        frame = ((0.0, 0.0, 0.0), ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)))
        local, _ = studio.to_car(frame, (0.0, 3.0, 1.0), (0, 0, 0, 1))
        self.assertEqual(local, (0.0, 3.0, 1.0))


if __name__ == "__main__":
    unittest.main()
