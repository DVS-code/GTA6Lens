# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The Studio: the Synthesizer's deck and the on-screen camera, on one thread.

Sixty times a second it moves the playhead and shows a camera through the
camera mod:
  * while the deck runs (playing, or showing the playhead), the sequence's;
  * else, while you move the camera from the PC (`steer`), a free camera
    that flies like a drone: forward and sideways along where it looks, up
    and down straight, turning left / right and up / down, easing into and
    out of motion. Key keeps the view as a key.
The phone's camera (server.py) steps aside while the Studio drives
(`driving`). Everything the window calls is thread-safe.
"""
from __future__ import annotations

import math
import threading
import time

from . import geom, synth

TICK_HZ = 60.0
SPEEDS = {"slow": 1.5, "normal": 5.0, "fast": 15.0}     # m/s at full stick
BOOST = 3.0                                             # Shift: this much faster
TURN = (80.0, 55.0)                                     # deg/s at full stick: yaw, pitch
EASE = 0.16                                             # s: how quickly it gets up to speed and stops


class Studio:
    def __init__(self, get_link):
        self._get_link = get_link
        self._lock = threading.RLock()
        self.deck = synth.Deck()
        self.new_space = "world"          # the space of a first shot
        self.message = ""
        self.driving = False              # our camera is on screen
        self.armed = False                # the Synthesizer page was opened (the phone shows Key)
        # the on-screen camera: None, or {pos, vel, yaw, pitch, roll, fov} (world, radians)
        self.free = None
        self.speed = "normal"
        self._steer = ((0.0, 0.0, 0.0), (0.0, 0.0), False)
        self._last_tick = time.perf_counter()
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True, name="g6l-studio")
        self._thread.start()

    # ---------------------------------------------------------- helpers
    def _link(self):
        link = self._get_link()
        if link is None or link.lost or not link.module_alive():
            return None
        return link

    def _say(self, text: str):
        self.message = text

    def close(self):
        self._stop.set()
        with self._lock:
            link = self._link()
            if link is not None and self.driving:
                try:
                    link.send_pose(None)
                except Exception:
                    pass

    def _capture(self, space: str):
        """The camera on screen in `space`: (pos, quat, fov), or None (said why)."""
        link = self._link()
        if link is None:
            self._say("Start the game with GTA6Lens first: the camera mod isn't answering.")
            return None
        cam = link.shown_camera()
        if cam is None:
            self._say("The game's camera isn't readable right now (loading or a menu?).")
            return None
        pos, quat, fov = cam
        if space == "car":
            vf = link.vehicle_frame()
            if vf is None:
                self._say("This shot rides on a vehicle: get in one, or press + Shot for a world shot.")
                return None
            pos, quat = to_car(vf, pos, quat)
        return pos, quat, fov

    # ---------------------------------------------------------- the deck
    def key(self) -> bool:
        """The camera on screen becomes a key at the playhead."""
        with self._lock:
            space = self.deck.space_for_key(self.new_space)
            got = self._capture(space)
            if got is None:
                return False
            pos, quat, fov = got
            self.deck.add_key(pos, quat, fov, space)
            si, ki = self.deck.selected
            self._say(f"Key {ki + 1} in {self.deck.seq.shots[si].name}. Next key at "
                      f"{self.deck.playhead:.1f} s.")
            return True

    def recapture_selected(self) -> bool:
        """The selected key takes the camera on screen."""
        with self._lock:
            sel = self.deck.selected
            if sel is None:
                return False
            si, ki = sel
            got = self._capture(self.deck.seq.shots[si].space)
            if got is None:
                return False
            pos, quat, fov = got
            self.deck.update_key(si, ki, pos=pos, quat=quat, fov=fov)
            return True

    def play_toggle(self):
        with self._lock:
            now = time.perf_counter()
            if self.deck.playing:
                self.deck.pause(now)
            elif self.deck.duration <= 0:
                self._say("Nothing to play yet: press Key to add camera keys.")
            else:
                self.free = None
                self.deck.play(now)

    def stop(self):
        """Back to the start: the camera returns to the phone or the game."""
        with self._lock:
            self.deck.stop()
            self.free = None

    # ---------------------------------------------------------- the on-screen camera
    def steer(self, move, look, boost=False):
        """Moves the on-screen camera: move (right, forward, up) and look (turn
        right, tilt up), each -1..1, held until the next call. The first move
        takes the camera from wherever it is now (the phone's, the game's, or
        the key on show)."""
        move = tuple(max(-1.0, min(1.0, float(v))) for v in move)
        look = tuple(max(-1.0, min(1.0, float(v))) for v in look)
        with self._lock:
            self._steer = (move, look, bool(boost))
            if self.free is None and any(abs(v) > 1e-3 for v in move + look):
                if self.deck.playing:
                    self.deck.pause(time.perf_counter())
                self._free_from_screen()
            if self.free is not None and self.deck.preview:
                self.deck.preview = False        # you've taken the camera from the playhead

    def _free_from_screen(self, game_camera=False):
        link = self._link()
        if link is None:
            self._say("Start the game with GTA6Lens first: the camera mod isn't answering.")
            return False
        if game_camera:
            g = link.game
            r, f, u = geom.basis_of(*g.cam_rot)
            got = (tuple(g.cam_pos), geom.q_from_cols(r, f, u), float(g.cam_fov))
        else:
            got = link.shown_camera()
        if got is None:
            self._say("The game's camera isn't readable right now (loading or a menu?).")
            return False
        pos, quat, fov = got
        self._set_free(pos, quat, fov)
        return True

    def _set_free(self, pos, quat, fov):
        pitch, roll, yaw = geom.q_angles(quat)
        self.free = {"pos": list(pos), "vel": [0.0, 0.0, 0.0], "yaw": yaw, "pitch": pitch,
                     "roll": roll, "fov": max(synth.FOV_LIMITS[0], min(synth.FOV_LIMITS[1], fov))}
        self._say("You have the camera: move it, then press Key to keep the view. Stop hands it back.")

    def free_from_game(self) -> bool:
        """The on-screen camera starts again where the game's own camera is."""
        with self._lock:
            self.deck.preview = False
            return self._free_from_screen(game_camera=True)

    def free_from_key(self) -> bool:
        """The on-screen camera goes to the selected key (to adjust it)."""
        with self._lock:
            sel = self.deck.selected
            if sel is None:
                self._say("Click a key on the timeline first.")
                return False
            shot = self.deck.seq.shots[sel[0]]
            key = shot.keys[sel[1]]
            pos, quat = key.pos, key.quat
            if shot.space == "car":
                link = self._link()
                vf = link.vehicle_frame() if link else None
                if vf is None:
                    self._say("That key rides on a vehicle: get in one first.")
                    return False
                pos, quat = to_world(vf, pos, quat)
            self.deck.playing = False
            self.deck.preview = False
            self._set_free(pos, quat, key.fov)
            self._say("At the key: move the camera, then press Use camera on screen to update it.")
            return True

    def free_level(self):
        with self._lock:
            if self.free:
                self.free["pitch"] = 0.0
                self.free["roll"] = 0.0

    def free_fov(self, fov: float):
        with self._lock:
            if self.free:
                self.free["fov"] = max(synth.FOV_LIMITS[0], min(synth.FOV_LIMITS[1], float(fov)))

    def free_info(self):
        """(pos, yaw, pitch, fov) of the on-screen camera in degrees, or None."""
        with self._lock:
            f = self.free
            if f is None:
                return None
            return (tuple(f["pos"]), math.degrees(f["yaw"]), math.degrees(f["pitch"]), f["fov"])

    def _fly(self, dt):
        f = self.free
        (mx, my, mz), (lx, ly), boost = self._steer
        f["yaw"] = geom.wrap(f["yaw"] - math.radians(TURN[0]) * lx * dt)       # turn right: clockwise
        f["pitch"] = max(-math.radians(85), min(math.radians(85), f["pitch"] + math.radians(TURN[1]) * ly * dt))
        speed = SPEEDS.get(self.speed, SPEEDS["normal"]) * (BOOST if boost else 1.0)
        sy, cy = math.sin(f["yaw"]), math.cos(f["yaw"])
        right, fwd = (cy, sy, 0.0), (-sy, cy, 0.0)
        want = [(right[i] * mx + fwd[i] * my) * speed + (mz * speed * 0.7 if i == 2 else 0.0) for i in range(3)]
        k = 1.0 - math.exp(-dt / EASE)
        f["vel"] = [v + (w - v) * k for v, w in zip(f["vel"], want)]
        f["pos"] = [p + v * dt for p, v in zip(f["pos"], f["vel"])]

    def seek(self, t: float):
        with self._lock:
            self.deck.seek(t, time.perf_counter())

    def edit(self, fn, *args, **kw):
        """Runs a deck edit under the lock (the window's way in)."""
        with self._lock:
            return fn(*args, **kw)

    def new_sequence(self):
        with self._lock:
            self.deck.load(synth.Sequence(name="Untitled"))

    def save_sequence(self, name: str) -> str:
        with self._lock:
            self.deck.seq.name = synth.safe_name(name)
            path = synth.save(self.deck.seq)
            self.deck.dirty = False
            self._say(f"Saved {path.stem}.")
            return path.stem

    def load_sequence(self, name: str) -> bool:
        with self._lock:
            try:
                seq = synth.load(synth.sequences_dir() / (synth.safe_name(name) + ".json"))
            except Exception as error:
                self._say(f"Couldn't open {name}: {error}")
                return False
            self.deck.load(seq)
            self._say(f"Opened {seq.name}.")
            return True

    # ---------------------------------------------------------- status
    def status(self) -> dict:
        with self._lock:
            d = self.deck
            return {
                "playhead": d.playhead if not d.playing else d.time(time.perf_counter()),
                "playing": d.playing, "preview": d.preview, "duration": d.duration,
                "loop": d.seq.loop, "shots": len(d.seq.shots), "name": d.seq.name, "dirty": d.dirty,
                "driving": self.driving, "message": self.message,
                "has_selection": d.selected is not None, "free": self.free is not None,
            }

    # ---------------------------------------------------------- the loop
    def _run(self):
        period = 1.0 / TICK_HZ
        next_at = time.perf_counter()
        while not self._stop.is_set():
            next_at += period
            wait = next_at - time.perf_counter()
            if wait < -0.1:
                next_at = time.perf_counter()
                wait = 0.0
            if self._stop.wait(max(0.0, wait)):
                break
            try:
                with self._lock:
                    self._tick()
            except Exception as error:   # keep the loop alive
                print(f"GTA6Lens studio tick failed: {error!r}")

    def _tick(self):
        now = time.perf_counter()
        dt = max(0.0, min(0.1, now - self._last_tick))
        self._last_tick = now
        link = self._link()
        d = self.deck
        d.tick(now)
        if link is None:
            self.driving = False
            return
        pose = d.pose_at(d.time(now)) if d.engaged else None
        if pose is not None:
            self.driving = bool(link.send_raw(pose.space, pose.pos, pose.quat, pose.fov))
        elif self.free is not None:
            self._fly(dt)
            f = self.free
            quat = geom.q_from_angles(f["pitch"], f["roll"], f["yaw"])
            self.driving = bool(link.send_raw("world", tuple(f["pos"]), quat, f["fov"]))
        elif self.driving:
            self.driving = False
            link.send_pose(None)


def to_car(frame, pos, quat):
    """A world camera (GTA VI's frame) in a vehicle's frame: metres along its
    right / forward / up from its origin, the look relative to it."""
    origin, axes = frame
    d = tuple(p - o for p, o in zip(pos, origin))
    local = tuple(geom.dot(d, a) for a in axes)
    cols = geom.q_cols(quat)
    lc = [tuple(geom.dot(c, a) for a in axes) for c in cols]
    return local, geom.q_from_cols(*lc)


def to_world(frame, pos, quat):
    origin, axes = frame
    wp = tuple(origin[i] + sum(axes[j][i] * pos[j] for j in range(3)) for i in range(3))
    cols = geom.q_cols(quat)
    wc = [tuple(sum(axes[j][i] * c[j] for j in range(3)) for i in range(3)) for c in cols]
    return wp, geom.q_from_cols(*wc)
