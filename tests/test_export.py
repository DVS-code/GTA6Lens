# SPDX-License-Identifier: GPL-3.0-or-later
"""Exports, end to end against a stand-in: a game that shows a known world
from the camera it is told, and real ffmpeg on the other end."""
import math
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import wave
from pathlib import Path
from unittest import mock

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent), str(HERE)]
from fakegame import FakeGame
from test_pano import truth, world
from gta6lens import camlink, config, director, export, geom, recording, scene


class Screen:
    """Draws the world the way the game's camera sees it, a little late."""

    def __init__(self, game, size, aspect, fps):
        self.game, self.size, self.n = game, size, 0
        w, h = size
        self.x, self.y = np.meshgrid((np.arange(w) + 0.5) / h * 2 - w / h, 1 - (np.arange(h) + 0.5) / h * 2)
        self.error, self.alive, self.lag = "", True, []

    def start(self):
        return True

    def close(self):
        self.alive = False

    def draw(self):
        v = self.game.view
        q = geom.q_from_angles(*v.rot)
        r, f, u = (np.array(a) for a in geom.q_cols(q))
        k = math.tan(math.radians(v.fov) / 2)
        d = self.x[..., None] * k * r + self.y[..., None] * k * u + f
        d /= np.linalg.norm(d, axis=-1, keepdims=True)
        img = np.zeros((*d.shape[:2], 4), np.uint8)
        img[..., :3] = np.clip(world(d), 0, 255).round()
        return img

    def latest(self):
        if not self.n:
            self.n += 1
            self.lag = [self.draw()]
        return self.n, self.lag[-1], 0.0

    def newer(self, than, timeout):
        time.sleep(0.004)
        self.lag = (self.lag + [self.draw()])[-3:]            # two frames behind
        self.n += 1
        return self.n, self.lag[0], 0.0


class Tone:
    """A game that beeps half way through the scene (and later than it was asked)."""
    pcm = 0.25

    def __init__(self, d, path):
        self.d, self.path, self.error, self.peak = d, path, "", 0

    def start(self):
        self.epoch = time.perf_counter() - 1.0                # it has been recording for a while
        self.began = None
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.listen, daemon=True)
        self.thread.start()
        return True

    def listen(self):
        while not self.stopped.is_set():
            if self.d.playing and self.began is None:
                self.began = time.perf_counter()
            time.sleep(0.001)

    def stop(self):
        self.stopped.set()
        self.thread.join()
        n = round((time.perf_counter() - self.epoch) * 48000)
        t = np.arange(n) / 48000 - (self.began - self.epoch) - export.SCREEN_DELAY
        beep = np.where((t > 0.5) & (t < 0.7), self.pcm * np.sin(t * 2 * np.pi * 880), 0) * 32767
        with wave.open(str(self.path), "wb") as f:
            f.setparams((2, 2, 48000, 0, "NONE", ""))
            f.writeframes(np.repeat(beep.astype("<i2")[:, None], 2, 1).tobytes())
        self.peak = int(np.abs(beep).max())


class ExportTests(unittest.TestCase):
    def setUp(self):
        if not config.find_ffmpeg():
            self.skipTest("no ffmpeg here")
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        there = lambda: Path(self.tmp.name)
        for target, name, new in ((scene, "folder", there), (config, "recordings_dir", there),
                                  (recording, "record_size", lambda w, h, q: (320, 180))):
            p = mock.patch.object(target, name, new)
            p.start()
            self.addCleanup(p.stop)
        self.game = FakeGame()
        self.game.refresh()
        self.stop = threading.Event()
        self.scales = []
        self.pump = threading.Thread(target=self.play_game, daemon=True)
        self.d = director.Director(lambda: self.game.link, autosave=False)
        self.d.in_game = True
        self.pump.start()
        self.addCleanup(self.finish)
        self.x = export.Exporter(self.d)
        self.x.window = lambda: (1, 640, 360)
        self.x.make_sound = lambda path: Tone(self.d, path)
        self.x.make_picture = lambda size, aspect, fps: Screen(self.game, size, aspect, fps)

    def finish(self):
        self.x.cancel()
        self.x.join(10)
        self.d.close()
        self.stop.set()
        self.pump.join(2)
        self.game.close()

    def play_game(self):
        """The mod's side: shows the newest camera it was given."""
        g = self.game
        while not self.stop.is_set():
            g.refresh()
            b, v = g.block, g.view
            if b.active:
                s = b.ring[b.head % camlink.RING]
                v.pos[:], v.rot[:], v.fov = tuple(s.pos), geom.q_angles(tuple(s.q)), b.fov
            self.scales.append(g.head.time_scale)
            time.sleep(0.002)

    def one_move(self, seconds=0.5):
        with self.d.edit() as s:
            q = geom.q_from_angles(0.1, 0.0, 0.7)
            c, _ = s.add_view((0, 0, 0), q, 50.0)
            s.add_view((1, 0, 0), q, 50.0, clip=c, at=seconds)

    def decode(self, path, w, h):
        out = subprocess.run([config.find_ffmpeg(), "-v", "error", "-i", str(path), "-vf",
                              "scale=in_color_matrix=bt709", "-f", "rawvideo", "-pix_fmt", "bgr24", "-"],
                             check=True, capture_output=True).stdout
        return np.frombuffer(out, np.uint8).reshape(-1, h, w, 3)

    def test_a_360_video_is_the_whole_world_level(self):
        self.one_move()
        self.d.seek(0.5)
        self.assertTrue(self.x.start(export.SPHERE, width=768, fps=8), self.x.error)
        self.x.join(60)
        self.assertEqual(self.x.error, "")
        got = self.decode(self.x.result, 768, 384)
        self.assertEqual(len(got), 4)
        self.assertIn(b"sv3d", self.x.result.read_bytes())
        turned = np.roll(truth(768), -round(-0.7 / (2 * math.pi) * 768), axis=1)   # ahead is where the camera looks
        off = np.abs(got[-1].astype(float) - np.clip(turned, 0, 255))
        self.assertLess(np.median(off), 6)
        self.assertLess(off.mean(), 10)
        self.assertIn(0.0, self.scales)                       # time stood still for the pictures
        self.assertIsNone(self.d.hold)
        self.assertEqual(self.d.playhead, 0.5)                # back where you were

    def sound(self, path):
        out = subprocess.run([config.find_ffmpeg(), "-v", "error", "-i", str(path), "-map", "0:a?", "-ac", "1", "-ar", "48000",
                              "-f", "s16le", "-"], capture_output=True).stdout
        return np.frombuffer(out, "<i2").astype(float)

    def test_a_360_video_has_the_sound_of_the_scene(self):
        self.one_move(1.0)
        self.assertTrue(self.x.start(export.SPHERE, width=384, fps=4), self.x.error)
        self.x.join(60)
        self.assertEqual(self.x.error, "")
        got = self.sound(self.x.result)
        self.assertAlmostEqual(len(got) / 48000, 1.0, delta=0.05)
        loud = np.nonzero(np.abs(got) > 2000)[0] / 48000
        self.assertAlmostEqual(loud[0], 0.5, delta=0.04)
        self.assertAlmostEqual(loud[-1], 0.7, delta=0.04)
        self.assertEqual(len(self.decode(self.x.result, 384, 192)), 4)     # and all of its pictures
        self.assertIn(b"sv3d", self.x.result.read_bytes())
        self.assertEqual([p.suffix for p in Path(self.tmp.name).iterdir()], [".mp4"])

    def test_a_silent_game_still_gives_a_360_video(self):
        self.one_move()
        with mock.patch.object(Tone, "pcm", 0.0):
            self.x.start(export.SPHERE, width=384, fps=4)
            self.x.join(60)
        self.assertEqual(self.x.error, "")
        self.assertIn("no sound: the game was silent", self.x.message)
        self.assertEqual(len(self.sound(self.x.result)), 0)

    def test_frame_by_frame_fades_and_can_be_stopped(self):
        self.one_move()
        with self.d.edit() as s:
            s.add_view((5, 0, 0), geom.q_from_angles(0, 0, 0), 50.0)
            s.set_length(s.clips[1], 0.5)
            s.set_transition(s.clips[1], scene.FADE, 0.5)
        self.assertTrue(self.x.start(export.SMOOTH, fps=8), self.x.error)
        self.x.join(60)
        self.assertEqual(self.x.error, "")
        got = self.decode(self.x.result, 320, 180)
        self.assertEqual(len(got), 8)
        self.assertLess(got[4].mean(), 3)
        self.assertGreater(got[0].mean(), 60)
        self.assertTrue(self.x.start(export.SMOOTH, fps=60))
        time.sleep(0.8)
        self.x.cancel()
        self.x.join(20)
        self.assertFalse(self.x.running)
        self.assertEqual(self.x.message, "Export stopped.")
        self.assertEqual([p.suffix for p in Path(self.tmp.name).iterdir()], [".mp4"])   # nothing half-done left

    def test_a_recording_is_cut_and_faded(self):
        raw, out = Path(self.tmp.name) / "raw.mp4", Path(self.tmp.name) / "out.mp4"
        ff = config.find_ffmpeg()
        subprocess.run([ff, "-v", "error", "-y", "-f", "lavfi", "-i", "color=red:s=320x180:r=30:d=1", "-f", "lavfi", "-i",
                        "color=white:s=320x180:r=30:d=3", "-f", "lavfi", "-i", "sine=d=4", "-filter_complex",
                        "[0][1]concat[v]", "-map", "[v]", "-map", "2:a", "-pix_fmt", "yuv420p", str(raw)], check=True)
        export.finish(ff, raw, out, 1.0, 2.0, [(1.0, 0.6)])
        got = self.decode(out, 320, 180).mean((1, 2))
        self.assertAlmostEqual(len(got), 60, delta=1)
        self.assertGreater(got[1].min(), 230)                 # white, not the red before
        self.assertLess(got[30].max(), 20)
        self.assertGreater(got[50].min(), 230)

    def test_says_why_it_cannot(self):
        self.assertFalse(self.x.start(export.SPHERE))
        self.assertIn("add a shot", self.x.error)


if __name__ == "__main__":
    unittest.main()
