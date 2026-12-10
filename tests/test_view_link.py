# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The camera on screen (the `View` part of the shared block), read through
camlink against a block in this test's own memory (standing in for the game)."""
import ctypes
import os
import time
import unittest

from gta6lens import camlink


class ViewLinkTests(unittest.TestCase):
    def setUp(self):
        self.buf = ctypes.create_string_buffer(64 * 1024)
        self.addr = ctypes.addressof(self.buf)
        b = camlink.Block.from_buffer(self.buf)
        b.magic, b.version = camlink.MAGIC, camlink.VERSION
        b.heartbeat = time.perf_counter()
        self.link = camlink.CameraLink(os.getpid(), block=self.addr, monitor=False)

    def tearDown(self):
        self.link._closed = True
        self.link._proc.close()

    def view(self):
        return camlink.View.from_buffer(self.buf, camlink.VIEW_AT)

    def test_layout_matches_the_mod(self):
        self.assertEqual(ctypes.sizeof(camlink.View), 56)
        self.assertEqual(camlink.View.pos.offset, 16)
        self.assertEqual(camlink.View.rot.offset, 40)
        self.assertEqual(camlink.View.fov.offset, 52)
        self.assertGreaterEqual(camlink.VIEW_AT, ctypes.sizeof(camlink.Block))

    def test_view_is_read_back(self):
        self.link._read_game()
        v = self.view()
        v.pos[0], v.pos[1], v.pos[2] = 12.0, -3.0, 40.0
        v.rot[2], v.fov, v.seq = 0.5, 48.0, 4
        pos, rot, fov = self.link.read_view()
        self.assertEqual(pos, (12.0, -3.0, 40.0))
        self.assertAlmostEqual(rot[2], 0.5)
        self.assertEqual(fov, 48.0)
        pos, quat, fov = self.link.shown_camera()
        self.assertEqual(pos[0], 12.0)
        self.assertEqual(len(quat), 4)

    def test_mid_write_is_not_read(self):
        self.link._read_game()
        self.view().seq = 5          # odd: the mod is writing
        self.assertIsNone(self.link.read_view())

    def test_old_mod_falls_back_to_the_game_camera(self):
        b = camlink.Block.from_buffer(self.buf)
        b.version = 1
        b.cam_pos[0], b.cam_fov = 7.0, 55.0
        self.view().pos[0] = 99.0
        self.link._read_game()
        self.assertFalse(self.link.view_supported)
        self.assertIsNone(self.link.read_view())
        pos, _quat, fov = self.link.shown_camera()
        self.assertEqual((pos[0], fov), (7.0, 55.0))


if __name__ == "__main__":
    unittest.main()
