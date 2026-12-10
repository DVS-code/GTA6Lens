# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The scene part of the shared block, read and written through camlink
against a block in this test's own memory (standing in for the game)."""
import ctypes
import os
import time
import unittest

from gta6lens import camlink


class SceneLinkTests(unittest.TestCase):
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

    def head(self):
        return camlink.SceneHead.from_buffer(self.buf, camlink.SCENE_AT)

    def test_app_side_lands_where_the_mod_reads(self):
        ents = [{"key": 1 << 31 | 5, "kind": 3, "model": 0xABCDEF0123, "driver": 0x77, "flags": 1,
                 "pos": (1.0, 2.0, 3.0), "rot": (0.1, 0.2, 0.3), "vel": (4.0, 5.0, 6.0)},
                {"key": 8, "kind": 1, "model": 0x99, "ride": 1 << 31 | 5, "motion": 4,
                 "pos": (1.0, 2.0, 4.0)}]
        self.assertTrue(self.link.write_scene(camlink.SM_PLAY, True, 7, 12.5, 3600, ents, 90.0))
        h = self.head()
        self.assertEqual((h.mode, h.watch, h.cmd, h.in_t, h.want_clock, h.in_n),
                         (camlink.SM_PLAY, 1, 7, 12.5, 3601, 2))
        self.assertAlmostEqual(h.radius, 90.0)
        self.assertEqual(h.in_seq % 2, 0)
        inp = (camlink.Ent * 2).from_buffer(self.buf, camlink.SCENE_IN)
        self.assertEqual(inp[0].model, 0xABCDEF0123)
        self.assertEqual(inp[1].ride, 1 << 31 | 5)
        self.assertEqual(tuple(inp[0].vel), (4.0, 5.0, 6.0))

    def test_mod_side_is_read_back(self):
        h = self.head()
        h.out_frame, h.out_t, h.clock, h.out_n = 3, 9.0, 4000, 1
        h.shown_pos[0], h.shown_fov = 12.0, 48.0
        h.puppets, h.pending, h.ack = 5, 1, 7
        out = (camlink.Ent * 1).from_buffer(self.buf, camlink.SCENE_OUT)
        out[0].key, out[0].kind, out[0].model = 2, 2, 0x1234
        sc = self.link.read_scene()
        self.assertEqual(sc["frame"], 3)
        self.assertEqual(sc["ents"][0]["model"], 0x1234)
        self.assertEqual((sc["puppets"], sc["pending"], sc["ack"]), (5, 1, 7))
        pos, quat, fov = self.link.shown_camera()
        self.assertEqual(pos[0], 12.0)
        self.assertEqual(fov, 48.0)

    def test_mid_write_is_not_read(self):
        self.head().out_seq = 5          # odd: the mod is writing
        self.assertIsNone(self.link.read_scene())

    def test_old_mod_has_no_scene(self):
        camlink.Block.from_buffer(self.buf).version = 1
        self.link._read_game()
        self.assertFalse(self.link.scene_supported)
        self.assertFalse(self.link.write_scene(camlink.SM_HOLD, False, 1, 0.0, None, []))


if __name__ == "__main__":
    unittest.main()
