# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Reliability checks for the 1.0.0 release: what happens when things go
wrong on a player's PC.

Run from the project root:  py -3.12 -m unittest discover -s tests -v
"""
import socket
import sys
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from gta6lens import core, recording, server, streaming


class ServerStartTests(unittest.TestCase):
    def test_a_taken_port_is_reported_not_hidden(self):
        """Something else holds the phone page's port: Start must say so
        instead of showing a QR code that leads nowhere."""
        hold = socket.socket()
        hold.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        hold.bind(("0.0.0.0", 0))
        hold.listen(1)
        port = hold.getsockname()[1]
        orch = core.Orchestrator()
        try:
            with mock.patch.object(core.config, "WEB_PORT", port), \
                    mock.patch.object(server, "server_log", lambda line: None), \
                    mock.patch.object(orch.switcher, "start"):
                status = orch.start(start_capture=False)
            self.assertIn(str(port), status["server_error"] or "")
            self.assertIsNone(orch.server)
        finally:
            hold.close()
            orch.stop()


class MediaServerTests(unittest.TestCase):
    def test_a_crashed_media_server_is_started_again(self):
        sc = streaming.StreamController()

        class Dead:
            returncode = 3

            def poll(self):
                return 3
        sc._mtx = Dead()
        starts = []
        sc.start_mediamtx = lambda: starts.append(1) or True
        sc._stop_capture = lambda: None
        self.assertFalse(sc._keep_mediamtx())
        self.assertEqual(starts, [1])
        self.assertIn("media server stopped", sc.last_error)
        self.assertFalse(sc._keep_mediamtx())                # still "dead" (the fake): waits 5 s
        self.assertEqual(starts, [1])
        sc._mtx_restarted = time.monotonic() - 10
        sc._keep_mediamtx()
        self.assertEqual(starts, [1, 1])


class PhoneInputTests(unittest.TestCase):
    def setUp(self):
        self.srv = server.HorizonServer(None, ("127.0.0.1", 8989))

    def test_odd_values_never_raise(self):
        for bad in ({"zoom": "big"}, {"zoom": float("nan")}, {"look": "up"}, {"pos": [1, "a", None]},
                    {"ev": [3, "x"]}, {"opts": {"smooth": ["x"]}}, {"lens": None}, {"gap": {}}):
            self.srv._ingest(bad)
            s = self.srv._sample
            self.assertEqual(s["zoom"], s["zoom"])                       # never NaN
            self.assertIn(s["opts"]["smooth"], ("off", "standard", "cinematic"))


class RecordingAudioTests(unittest.TestCase):
    def test_a_missing_sound_device_ends_the_audio_cleanly(self):
        """The sound device fails to open: the audio input must close so
        ffmpeg records the video alone instead of waiting forever."""
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        port = listener.getsockname()[1]
        audio = recording._LoopbackAudio.__new__(recording._LoopbackAudio)
        audio.rate, audio.channels = 48000, 2
        audio._device = {"index": 0}

        class PA:
            def open(self, **kw):
                raise OSError("device unplugged")
        audio._pa = PA()
        import threading
        stop = threading.Event()
        fake_pyaudio = mock.Mock(paInt16=8)
        with mock.patch.dict(sys.modules, {"pyaudiowpatch": fake_pyaudio}):
            t = threading.Thread(target=audio.pump, args=(port, stop))
            t.start()
            conn, _ = listener.accept()
            conn.settimeout(3)
            self.assertEqual(conn.recv(10), b"")                         # closed: EOF, no hang
            t.join(3)
        self.assertFalse(t.is_alive())
        conn.close()
        listener.close()


if __name__ == "__main__":
    unittest.main()
