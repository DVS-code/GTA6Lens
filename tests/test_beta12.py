# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Beta 12 fixes from tester feedback: capture follows a game resolution
change (ultrawide crop), realistic walking, Lock (dolly), recording quality.

Run from the project root:  py -3.12 -m unittest discover -s tests -v
"""
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from gta6lens import streaming


class ResizeRestartTests(unittest.TestCase):
    def make(self):
        sc = streaming.StreamController()
        starts = []
        sc.capture_alive = lambda: bool(starts)
        sc._start_window = lambda window: (starts.append(window[1:]), setattr(sc, "mode", sc.WINDOW))
        sc._start_direct = lambda window: starts.append(window[1:])
        sc._stop_capture = lambda: None
        return sc, starts

    def test_restarts_when_the_game_resolution_changes(self):
        sc, starts = self.make()
        size = {"v": (1920, 1080)}
        with mock.patch.object(streaming.game, "game_pid", return_value=42), \
                mock.patch.object(streaming.game, "main_window", side_effect=lambda pid: (1, *size["v"])):
            sc._tick()
            sc._tick()
            self.assertEqual(starts, [(1920, 1080)])               # steady: no restart
            size["v"] = (3440, 1440)
            sc._tick()
            self.assertEqual(len(starts), 1)                       # waits one check (mid-resize)
            sc._tick()
            self.assertEqual(starts[-1], (3440, 1440))             # restarted for the new size
            sc._tick()
            self.assertEqual(len(starts), 2)

    def test_a_passing_size_during_a_drag_doesnt_restart(self):
        sc, starts = self.make()
        sizes = iter([(1920, 1080), (1700, 1000), (1920, 1080), (1920, 1080)])
        with mock.patch.object(streaming.game, "game_pid", return_value=42), \
                mock.patch.object(streaming.game, "main_window", side_effect=lambda pid: (1, *next(sizes))):
            for _ in range(4):
                sc._tick()
        self.assertEqual(starts, [(1920, 1080)])


class QualityTests(unittest.TestCase):
    def make(self, recording):
        sc = streaming.StreamController(hold_restarts=lambda: recording["on"])
        starts = []
        sc.capture_alive = lambda: bool(starts)
        sc._start_window = lambda window: (starts.append(sc.bitrate), setattr(sc, "mode", sc.WINDOW))
        sc._stop_capture = lambda: None
        return sc, starts

    def test_live_view_stays_light_when_recordings_have_their_own_capture(self):
        recording = {"on": False}
        sc, starts = self.make(recording)
        with mock.patch.object(streaming.game, "game_pid", return_value=42),                 mock.patch.object(streaming.game, "main_window", return_value=(1, 2560, 1440)):
            sc._tick()
            sc.set_quality("max")
            sc._tick()
            self.assertEqual(starts, ["12M"])                      # no restart, no heavier stream

    def test_without_that_capture_the_live_stream_carries_the_quality(self):
        recording = {"on": False}
        sc, starts = self.make(recording)
        sc.dedicated_failed = True
        with mock.patch.object(streaming.game, "game_pid", return_value=42),                 mock.patch.object(streaming.game, "main_window", return_value=(1, 2560, 1440)):
            sc._running_pid = 42                                   # same game session
            sc._tick()
            recording["on"] = True
            sc.set_quality("max")
            sc._tick()
            self.assertEqual(starts, ["12M"])                      # held while recording
            recording["on"] = False
            sc._tick()
            self.assertEqual(starts, ["12M", "50M"])
            sc.set_quality("nonsense")
            sc._tick()
            self.assertEqual(starts, ["12M", "50M"])

    def test_a_failed_recording_capture_falls_back_to_the_live_stream(self):
        sc = streaming.StreamController()
        sc.set_quality("high")
        self.assertEqual(sc.bitrate, "12M")
        sc.dedicated_failed = True
        self.assertEqual((sc.bitrate_bps, sc.nvenc_preset), (30_000_000, "p3"))
        self.assertIsNone(sc.recording_source())


class RecordingCaptureTests(unittest.TestCase):
    def test_record_sizes(self):
        from gta6lens import recording
        self.assertEqual(recording.record_size(608, 1080, "high"), (1080, 1920))     # 1080p portrait slice
        self.assertEqual(recording.record_size(810, 1440, "high"), (1080, 1920))     # 1440p ultrawide
        self.assertEqual(recording.record_size(810, 1440, "max"), (1080, 1920))      # never below 1920
        self.assertEqual(recording.record_size(1214, 2160, "max"), (1214, 2160))     # 4K: native pixels
        self.assertEqual(recording.record_size(2560, 1440, "max"), (2560, 1440))     # landscape 1440p
        self.assertEqual(recording.record_size(3840, 2160, "high"), (1920, 1080))

    def test_own_window_capture(self):
        from gta6lens import recording
        rec = recording.Recorder()
        rec.set_quality("max")
        rec.source = lambda: {"hwnd": 77, "client": (3440, 1440), "aspect": (9, 16), "fps": 60,
                              "encoder": "h264_nvenc"}
        args, video = rec._dedicated_input()
        source = args[args.index("-i") + 1]
        self.assertIn("gfxcapture=hwnd=77", source)
        self.assertIn(":width=1080:height=1920", source)            # 1440p slice, at least 1920
        self.assertIn(":crop_left=1314:", source)                  # the centred 9:16 slice
        self.assertEqual(video[video.index("-c:v") + 1], "h264_nvenc")
        self.assertEqual(video[video.index("-b:v") + 1], "50000000")
        rec.source = lambda: None
        self.assertIsNone(rec._dedicated_input())


class AttachRetryTests(unittest.TestCase):
    def test_only_what_a_retry_cant_fix_stops_the_retries(self):
        from gta6lens import desktop
        final = desktop.MainWindow.AUTO_FINAL
        retry = ("The camera mod is in the game and starts once you're in story mode "
                 "(not the main menu or a loading screen).")
        self.assertFalse(any(f in retry for f in final))
        for message in ("Another Z-ROX mod (like VITrainer) is already in this game session, and "
                        "loading GTA6Lens would switch it off.",
                        "GTA VI 1.0.2.1 wasn't found in the running game.",
                        "The camera mod (gta6lens_cam.dll) or its loader is missing from this GTA6Lens."):
            self.assertTrue(any(f in message for f in final), message)
