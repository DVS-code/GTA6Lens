# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""One camera shot: what the camera rig (rig.py) hands to the camera link
(camlink.CameraLink.send_pose) about 90 times a second.

Frame: x right, y up, z forward. Rotations are quaternions (x, y, z, w);
+yaw turns right, +pitch looks down.

  space    "car": pos is metres from the driver's eye along the vehicle's
                  right / up / forward axes, quat a look in the vehicle's frame.
           "world": Freecam. pos is the head's own offset (AR phones), quat the
                  look, move the walking velocity in m/s (right, up, forward
                  along where the camera looks).
  restart  Freecam starts again from the driver's eye / the game's camera
           whenever this number changes (recenter, switching views).
  fov      degrees as the phone sees them (camlink maps them to the game).
  level    Car View: keep the horizon level instead of tilting with the car.
  drone    Freecam: glide to a stop instead of stopping at once.
  fly      Freecam: may go below the ground near the vehicle.
  steady   Steadycam: a heavier camera that settles into each move.
"""
from __future__ import annotations

import math
from dataclasses import dataclass


def quat_from_euler(pitch_deg: float, yaw_deg: float, roll_deg: float):
    """q = yaw(about y) * pitch(about x) * roll(about z), degrees, as (x, y, z, w)."""
    hp, hy, hr = (math.radians(a) / 2 for a in (pitch_deg, yaw_deg, roll_deg))
    sp, cp = math.sin(hp), math.cos(hp)
    sy, cy = math.sin(hy), math.cos(hy)
    sr, cr = math.sin(hr), math.cos(hr)
    return (cy * sp * cr + sy * cp * sr,
            sy * cp * cr - cy * sp * sr,
            cy * cp * sr - sy * sp * cr,
            cy * cp * cr + sy * sp * sr)


@dataclass
class Shot:
    space: str = "car"
    pos: tuple = (0.0, 0.0, 0.0)
    quat: tuple = (0.0, 0.0, 0.0, 1.0)
    fov: float = 70.0
    move: tuple = (0.0, 0.0, 0.0)
    restart: int = 0
    level: bool = False
    drone: bool = False
    fly: bool = False
    steady: bool = False
