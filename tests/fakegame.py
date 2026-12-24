# SPDX-License-Identifier: GPL-3.0-or-later
"""The camera mod's shared block in this process's own memory, standing in
for the game."""
import ctypes
import os
import time

from gta6lens import camlink


class FakeGame:
    def __init__(self, version=camlink.VERSION):
        self.buf = ctypes.create_string_buffer(64 * 1024)
        self.block = camlink.Block.from_buffer(self.buf)
        self.block.magic, self.block.version = camlink.MAGIC, version
        self.view = camlink.View.from_buffer(self.buf, camlink.VIEW_AT)
        self.head = camlink.Head.from_buffer(self.buf, camlink.SCENE_AT)
        self.wants = (camlink.Want * camlink.SCENE_MAX).from_buffer(self.buf, camlink.SCENE_AT + 48)
        self.state = camlink.SceneState.from_buffer(self.buf, camlink.SCENE_STATE_AT)
        self.rows = (camlink.Is * camlink.SCENE_MAX).from_buffer(self.buf, camlink.SCENE_STATE_AT + 88)
        self.view.fov = 50.0
        self.beat()
        self.link = camlink.CameraLink(os.getpid(), block=ctypes.addressof(self.buf), monitor=False)

    def beat(self):
        self.block.heartbeat = self.block.game_t = time.perf_counter()

    def drive(self, pos, heading=0.0, vel=(0, 0, 0)):
        from gta6lens import scene
        _, ax = scene.frame_of(pos, heading)
        b = self.block
        b.in_vehicle = 1
        b.veh_pos[:], b.veh_vel[:] = pos, vel
        b.veh_axes[:] = [v for a in ax for v in a]
        b.ped_pos[:] = pos

    def refresh(self):
        self.beat()
        self.link._read_game()

    def camera(self):
        """The newest pose the app sent: (space, pos, fov), or None."""
        b = self.block
        return (b.space, tuple(b.ring[b.head].pos), b.fov) if b.active else None

    def close(self):
        self.link._closed = True
        self.link._proc.close()
