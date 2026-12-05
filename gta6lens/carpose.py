# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The player's vehicle in the world, as the camera mod publishes it.

The mod writes the vehicle's position, axes and velocity into its shared
block every game tick (camlink reads it), so nothing here touches game
memory itself. CarTracker keeps the interface the rest of GTA6Lens uses
(pose, speed, address, bounds, others) and follows whichever link is current.
"""
from __future__ import annotations

import math

from .camlink import VehiclePose as CarPose   # noqa: F401  (pos, axes [right, up, forward])


def _orthonormal(cols):
    for c in cols:
        if abs(sum(v * v for v in c) - 1.0) > 0.03:
            return False
    for a, b in ((0, 1), (0, 2), (1, 2)):
        if abs(sum(x * y for x, y in zip(cols[a], cols[b]))) > 0.03:
            return False
    return True


def pose_from_dict(d):
    try:
        pos = [float(v) for v in d["pos"]][:3]
        axes = [[float(v) for v in a][:3] for a in d["axes"]][:3]
        if len(pos) == 3 and len(axes) == 3 and all(len(a) == 3 for a in axes) \
                and all(math.isfinite(v) for v in pos) and _orthonormal(axes):
            return CarPose(pos, axes)
    except (KeyError, TypeError, ValueError):
        pass
    return None


class CarTracker:
    """The current link's vehicle. link_source() returns the CameraLink, or None."""

    def __init__(self, link_source=lambda: None):
        self._link_source = link_source

    def _link(self):
        link = self._link_source()
        return link if link is not None and not getattr(link, "lost", False) else None

    def pose(self, max_age=0.0):
        link = self._link()
        return link.car_pose(max_age=max_age or 0.1) if link else None

    def speed(self, max_age=0.05):
        link = self._link()
        return link.speed(max_age=max_age or 0.1) if link else None

    def address(self):
        link = self._link()
        return (int(link.game.veh_addr) or None) if link and link.game.in_vehicle else None

    def bounds(self):
        return None

    def others(self, max_age=0.1, traffic=True):
        return []

    def close(self):
        pass
