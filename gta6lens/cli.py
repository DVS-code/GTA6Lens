# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA6Lens CLI -- low-level camera tools for development.

Usage (GTA VI running in story mode):
    py -3.12 -m gta6lens.cli check
    py -3.12 -m gta6lens.cli attach
    py -3.12 -m gta6lens.cli status
    py -3.12 -m gta6lens.cli test-pose [--seconds N] [--yaw D --pitch D --roll D]
                                       [--x M --y M --z M] [--fov D] [--level] [--freecam]

`check` links the camera mod with the game file offline (no game needed).
`attach` loads the camera mod and connects (like Take camera in GTA6Lens).
`test-pose` holds one pose for a few seconds, then gives the camera back:
Car View by default (offsets from the driver's eye), --freecam for a
Freecam pose (offsets from the game camera).
"""
from __future__ import annotations

import argparse
import json
import sys
import time

from . import companion
from .shot import Shot, quat_from_euler


def _check(_args) -> int:
    ok, message = companion.check_mod()
    print(("OK " if ok else "FAILED ") + message)
    return 0 if ok else 1


def _link():
    res = companion.attach(progress=print)
    print(res.message)
    return res.link if res.ok else None


def _attach(_args) -> int:
    link = _link()
    if link is None:
        return 1
    link.close()
    return 0


def _status(_args) -> int:
    link = _link()
    if link is None:
        return 1
    try:
        time.sleep(1.0)
        print(json.dumps(link.status(), indent=1))
    finally:
        link.close()
    return 0


def _test_pose(args) -> int:
    link = _link()
    if link is None:
        return 1
    quat = quat_from_euler(args.pitch, args.yaw, args.roll)
    end = time.time() + args.seconds
    sent = 0
    space = "world" if args.freecam else "car"
    try:
        time.sleep(0.5)
        while time.time() < end:
            sent += link.send_pose(Shot(space=space, pos=(args.x, args.y, args.z),
                                        quat=quat, fov=args.fov, level=args.level))
            time.sleep(1.0 / 90)
        print(json.dumps(link.status(), indent=1))
    finally:
        link.send_pose(None)
        link.close()
    print(f"Sent {sent} poses over {args.seconds}s, then gave the camera back.")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="gta6lens")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("check", help="link the camera mod with the game file offline")
    sub.add_parser("attach", help="load the camera mod and connect")
    sub.add_parser("status", help="attach and print the camera status")
    tp = sub.add_parser("test-pose", help="hold a pose for a few seconds")
    tp.add_argument("--seconds", type=float, default=5.0)
    tp.add_argument("--yaw", type=float, default=0.0)
    tp.add_argument("--pitch", type=float, default=0.0)
    tp.add_argument("--roll", type=float, default=0.0)
    tp.add_argument("--x", type=float, default=0.0)
    tp.add_argument("--y", type=float, default=0.0)
    tp.add_argument("--z", type=float, default=0.0)
    tp.add_argument("--fov", type=float, default=70.0)
    tp.add_argument("--level", action="store_true")
    tp.add_argument("--freecam", action="store_true")
    args = ap.parse_args(argv)
    return {"check": _check, "attach": _attach, "status": _status, "test-pose": _test_pose}[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())
