# SPDX-License-Identifier: GPL-3.0-or-later
"""The game's sound: blocks land where they belong in time."""
import io
import os
import subprocess
import sys
import tempfile
import unittest
import wave
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from gta6lens import gamesound


class TrackTests(unittest.TestCase):
    def test_gaps_are_silence_and_jitter_is_ignored(self):
        file = io.BytesIO()
        block = np.full((480, 2), 1000, "<i2").tobytes()            # 10 ms
        with wave.open(file, "wb") as out:
            out.setparams((2, 2, gamesound.RATE, 0, "NONE", ""))
            t = gamesound.Track(out, 100.0)
            for at in (100.0, 100.012, 100.019, 100.5, 100.51):
                t.add(block, at)
            self.assertEqual(t.peak, 1000)
        file.seek(0)
        with wave.open(file) as got:
            pcm = np.frombuffer(got.readframes(got.getnframes()), "<i2")[::2]
        self.assertEqual(len(pcm), 24960)                           # 0.52 s
        self.assertTrue((pcm[:1440] == 1000).all())
        self.assertTrue((pcm[1440:24000] == 0).all())
        self.assertTrue((pcm[24000:] == 1000).all())

    @unittest.skipUnless(sys.platform == "win32", "Windows only")
    def test_records_a_program(self):
        with tempfile.TemporaryDirectory() as folder:
            tone, out = os.path.join(folder, "tone.wav"), os.path.join(folder, "out.wav")
            with wave.open(tone, "wb") as f:                        # -55 dB: next to nothing on the speakers
                f.setparams((1, 2, 48000, 0, "NONE", ""))
                f.writeframes((60 * np.sin(2 * np.pi * 880 * np.arange(24000) / 48000)).astype("<i2").tobytes())
            code = "import winsound, time, sys; time.sleep(1); winsound.PlaySound(sys.argv[1], winsound.SND_FILENAME)"
            player = subprocess.Popen([sys.executable, "-c", code, tone], creationflags=0x08000000)
            s = gamesound.GameSound(player.pid, out)
            started = s.start()
            player.wait(20)
            s.stop()
            self.assertFalse(s._thread.is_alive())
            if not started or not s.peak:
                self.skipTest(f"no sound device here ({s.error})")
            self.assertEqual(s.error, "")
            with wave.open(out) as f:
                got = np.frombuffer(f.readframes(f.getnframes()), "<i2")[::2]
        self.assertAlmostEqual(np.argmax(np.abs(np.fft.rfft(got))) * 48000 / len(got), 880, delta=2)

    def test_no_game_no_sound(self):
        s = gamesound.GameSound(None, "x.wav")
        self.assertFalse(s.start())
        self.assertTrue(s.error)


if __name__ == "__main__":
    unittest.main()
