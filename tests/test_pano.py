# SPDX-License-Identifier: GPL-3.0-or-later
"""360 video: six views of a known world make the right panorama, brightness
is matched, and a tagged MP4 still plays and is recognised as 360."""
import json
import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from gta6lens import config, geom, pano


def world(d):
    """A smooth coloured world: the colour seen in direction d."""
    return np.stack([110 + 90 * np.sin(3 * d[..., 0] + 1), 110 + 90 * np.sin(4 * d[..., 1]),
                     110 + 90 * np.sin(3 * d[..., 2] + d[..., 0])], -1)


def views(n, fov=pano.FACE_FOV, gains=(1,) * 6):
    t = math.tan(math.radians(fov) / 2)
    s = ((np.arange(n) + 0.5) / n * 2 - 1) * t
    x, y = np.meshgrid(s, -s)
    out = []
    for q, g in zip(pano.face_quats(), gains):
        r, f, u = (np.array(v) for v in geom.q_cols(q))
        d = x[..., None] * r + y[..., None] * u + f
        d /= np.linalg.norm(d, axis=-1, keepdims=True)
        out.append(np.clip(world(d) * g, 0, 255).round().astype(np.uint8))
    return out


def truth(w):
    lon = (np.arange(w) + 0.5) / w * 2 * np.pi - np.pi
    lat = np.pi / 2 - (np.arange(w // 2) + 0.5) / (w // 2) * np.pi
    la, lo = np.meshgrid(lat, lon, indexing="ij")
    return world(np.stack([np.sin(lo) * np.cos(la), np.cos(lo) * np.cos(la), np.sin(la)], -1))


class ViewTests(unittest.TestCase):
    def test_every_view_survives_the_games_angles_at_every_heading(self):
        """Straight up and down too, where a sloppy conversion turns the picture round."""
        for tenth in range(0, 3600, 3):
            for name, q in zip(pano.FACES, pano.face_quats(geom.q_from_angles(0.0, 0.0, math.radians(tenth / 10)))):
                back = geom.q_from_angles(*geom.q_angles(q))
                self.assertGreater(abs(geom.dot(q, back)), 0.999999, (name, tenth / 10))


class StitchTests(unittest.TestCase):
    def test_the_whole_sphere_is_right(self):
        s = pano.Stitcher(768, 256)
        self.addCleanup(s.close)
        off = np.abs(s.stitch(views(256), match=False).astype(float) - truth(768))
        self.assertLess(off.max(), 3.0)

    def test_brightness_is_matched(self):
        s = pano.Stitcher(768, 256)
        self.addCleanup(s.close)
        faces = views(256, gains=(1.0, 0.7, 1.2, 0.9, 1.3, 0.6))
        rough, ratio = (s.stitch(faces, match=m).astype(float) / truth(768) for m in (False, True))
        self.assertLess(ratio.std(), 0.6 * rough.std())
        self.assertTrue(0.8 < ratio.mean() < 1.25)

    def test_the_game_darkens_the_top_of_the_screen(self):
        s = pano.Stitcher(768, 256)
        self.addCleanup(s.close)
        up = np.clip(1 - (np.arange(256) + 0.5) / 128, 0, 1)[:, None, None]
        faces = [(f * (1 - 0.22 * up ** 3)).astype(np.uint8) if i < 4 else f for i, f in enumerate(views(256))]
        rough, ratio = (s.stitch(faces, match=m).astype(float) / truth(768) for m in (False, True))
        def off(r):                            # around the seams with the view up
            return np.abs(r.mean(2) - 1)[80:120].mean()
        self.assertLess(off(ratio), 0.7 * off(rough))

    def test_views_that_agree_are_left_alone(self):
        s = pano.Stitcher(768, 256)
        self.addCleanup(s.close)
        faces = views(256)
        off = s.stitch(faces, match=False).astype(float) - s.stitch(faces)
        self.assertLess(np.abs(off).max(), 5)

    def test_ahead_is_in_the_middle_and_left_is_left(self):
        s = pano.Stitcher(400, 64)
        self.addCleanup(s.close)
        faces = [np.full((64, 64, 3), 40 * i + 20, np.uint8) for i in range(6)]
        out = s.stitch(faces, match=False)
        for (x, y), i in {(200, 100): 0, (100, 100): 1, (2, 100): 2, (300, 100): 3, (200, 3): 4, (200, 196): 5}.items():
            self.assertAlmostEqual(int(out[y, x, 0]), 40 * i + 20, delta=1)


class TagTests(unittest.TestCase):
    def setUp(self):
        self.ffmpeg = config.find_ffmpeg()
        if not self.ffmpeg:
            self.skipTest("no ffmpeg here")
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def make(self, *extra):
        out = Path(self.tmp.name) / "v.mp4"
        subprocess.run([self.ffmpeg, "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=256x128:r=30:d=1", "-f", "lavfi",
                        "-i", "sine=d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", *extra, str(out)], check=True)
        return out

    def frames(self, path):
        return subprocess.run([self.ffmpeg, "-v", "error", "-i", str(path), "-f", "framemd5", "-"], check=True,
                              capture_output=True, text=True).stdout

    def test_a_tagged_file_is_360_and_still_plays(self):
        for extra in ((), ("-movflags", "+faststart")):
            path = self.make(*extra)
            before = self.frames(path)
            pano.tag_360(path)
            self.assertEqual(self.frames(path), before)
            probe = Path(self.ffmpeg).with_name("ffprobe.exe")
            if probe.is_file():
                got = json.loads(subprocess.run([str(probe), "-v", "error", "-show_streams", "-of", "json", str(path)],
                                                check=True, capture_output=True, text=True).stdout)
                side = got["streams"][0]["side_data_list"]
                self.assertIn("equirectangular", [s.get("projection") for s in side])
            data = path.read_bytes()
            self.assertIn(b"GSpherical:Spherical>true", data)
            n = len(data)
            pano.tag_360(path)                              # twice is fine for the XML
            self.assertEqual(path.read_bytes().count(b"<GSpherical:Spherical>"), 1)
            self.assertGreaterEqual(path.stat().st_size, n)

    def test_other_files_are_left_alone(self):
        path = Path(self.tmp.name) / "x.mp4"
        path.write_bytes(b"\0\0\0\x10ftypisom\0\0\0\0")
        with self.assertRaises(ValueError):
            pano.tag_360(path)
        self.assertEqual(path.stat().st_size, 16)


if __name__ == "__main__":
    unittest.main()
