# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The director: plays a scene (scene.py) in the game, on one thread.

Ninety times a second it moves the playhead and tells the camera mod what to
show and what stands where:
  * the scene's camera while it plays or while you scrub (`showing`);
  * else the camera you fly from the window (`free`), which gets up to speed
    and slows down gently, and goes faster the longer you hold a key;
  * else nothing: the camera is the phone's or the game's.
The scene's props, people and vehicles are in the game as long as `in_game`
is on. The phone's camera (server.py) waits while `driving`. Everything the
window calls is thread-safe.
"""
from __future__ import annotations

import json
import math
import threading
import time
from contextlib import contextmanager

from . import camlink, geom, rig, scene
from .scene import PLAYER, PLAYER_CAR

TICK_HZ = 90.0
ROOM = {"ped": 0.5, "prop": 1.5, "vehicle": 2.7}      # m around one whose size isn't known (yet)
SPEED_LIMITS = (0.2, 80.0)       # m/s
FAST, SLOW = 4.0, 0.25           # Shift, Ctrl
TURN = (75.0, 55.0)              # degrees a second with the arrow keys
GLIDE = 0.18                     # s: getting up to speed and stopping
LOOK_GLIDE = 0.05                # s: the mouse look's smoothing
RAMP_FROM = 0.3                  # a held key starts at this share of the speed
UNDO_DEPTH = 100

# Where a camera sits on a car, in the car's own axes. The phone's six Car
# Views keep their place at the driver's eye; the rest hang on the car's box:
# (across, along, up) as shares of its half width / from its middle to its
# nose or tail / of its height, then metres further out, then where it looks
# (yaw to the left, pitch up) and its zoom.
SEATS = {"Driver": ("driver", 0, 0, 55), "Passenger": ("passenger", 0, 0, 55)}
MOUNTS = {
    "Bonnet": ((0.0, 0.42, 0.74), (0.0, 0.0, 0.10), 0, -3, 55),
    "Bumper": ((0.0, 1.0, 0.30), (0.0, 0.10, 0.0), 0, 0, 60),
    "Roof": ((0.0, -0.05, 1.0), (0.0, 0.0, 0.22), 0, -5, 55),
    "Window": ((1.0, 0.05, 0.78), (0.18, 0.0, 0.0), 0, -1, 55),
    "Wheel": ((1.0, 0.95, 0.22), (0.30, 0.0, 0.0), 170, 2, 60),
    "Boot": ((0.0, -1.0, 0.85), (0.0, -0.35, 0.12), 0, -4, 55),
    "Chase": ((0.0, -1.0, 1.0), (0.0, -4.0, 0.75), 0, -7, 50),
    "Rear low": ((0.0, -1.0, 0.20), (0.0, -2.2, 0.0), 0, 4, 60),
    "Lead": ((0.0, 1.0, 0.55), (0.0, 3.4, 0.0), 180, -2, 45),
    "Side": ((1.0, 0.0, 0.55), (3.6, 0.0, 0.0), 90, -2, 50),
    "Face": ((0.0, 0.40, 0.80), (0.0, 0.0, 0.10), 180, -2, 45),
}
DEFAULT_BOX = (-0.95, -2.3, -0.65, 0.95, 2.3, 0.80)      # lowest corner, highest


def mount_view(name, box=None, eye=camlink.DEFAULT_EYE):
    """(pos, quat, fov) of a mount in the car's frame (right, forward, up)."""
    if box is None or not (0.4 < box[3] - box[0] < 12 and 0.8 < box[4] - box[1] < 60 and 0.3 < box[5] - box[2] < 20):
        box = DEFAULT_BOX
    side = 1.0 if eye[0] <= 0 else -1.0                  # the passenger's side
    if name in SEATS:
        where, yaw, pitch, fov = SEATS[name]
        p = rig.mount(where, rig.DEFAULT_DIMS, -2.0 * eye[0])
        p = tuple(a + b for a, b in zip(eye, p))
        pos = (p[0], p[2], p[1])
    else:
        (x, y, z), out, yaw, pitch, fov = MOUNTS[name]
        x0, y0, z0, x1, y1, z1 = box
        mid = (x0 + x1) / 2, (y0 + y1) / 2
        pos = (mid[0] + side * (x * (x1 - x0) / 2 + out[0]), mid[1] + y * (y1 - y0) / 2 + out[1],
               z0 + z * (z1 - z0) + out[2])
    return pos, geom.q_from_angles(math.radians(pitch), 0.0, math.radians(yaw * side)), float(fov)


def _forward(quat):
    return geom.q_cols(quat)[1]


def _rise(pos, target, angle, radius_scale=1.0, up=0.0):
    """pos turned around the target by angle (radians), closer or further, and higher."""
    dx, dy = pos[0] - target[0], pos[1] - target[1]
    c, s = math.cos(angle), math.sin(angle)
    return (target[0] + (dx * c - dy * s) * radius_scale, target[1] + (dx * s + dy * c) * radius_scale, pos[2] + up)


# name: seconds
MOVES = {"Push in": 4.0, "Pull out": 4.0, "Slide left": 4.0, "Slide right": 4.0, "Orbit left": 6.0,
         "Orbit right": 6.0, "Crane up": 5.0, "Crane down": 5.0, "Dolly zoom": 4.0}


def camera_move(name, pos, quat, fov, target):
    """[(t, pos, quat, fov)] of a ready-made move from a view around what it looks at."""
    far = max(1.5, math.dist(pos, target))
    secs = MOVES[name]
    right, fwd = geom.q_cols(quat)[0], tuple((t - p) / far for p, t in zip(pos, target))

    def go(v, d):
        return tuple(p + a * d for p, a in zip(pos, v))
    if name == "Push in":
        return [(0.0, pos, quat, fov), (secs, go(fwd, far * 0.6), quat, fov)]
    if name == "Pull out":
        return [(0.0, pos, quat, fov), (secs, go(fwd, -far * 0.8), quat, fov)]
    if name.startswith("Slide"):
        d = max(1.5, far * 0.35) * (-1 if name.endswith("left") else 1)
        return [(0.0, go(right, -d), quat, fov), (secs, go(right, d), quat, fov)]
    if name.startswith("Orbit"):
        turn = math.radians(120) * (-1 if name.endswith("left") else 1)
        out = []
        for i in range(7):
            p = _rise(pos, target, turn * i / 6)
            out.append((secs * i / 6, p, scene.look_at(p, target), fov))
        return out
    if name.startswith("Crane"):
        up = max(2.0, far * 0.7) * (1 if name.endswith("up") else -1)
        if up < 0:                                       # comes down to this view
            top = (pos[0], pos[1], pos[2] - up)
            return [(0.0, top, scene.look_at(top, target), fov), (secs, pos, scene.look_at(pos, target), fov)]
        top = (pos[0], pos[1], pos[2] + up)
        return [(0.0, pos, scene.look_at(pos, target), fov), (secs, top, scene.look_at(top, target), fov)]
    # Dolly zoom: what it looks at stays as big while the camera goes in
    out = []
    size = math.tan(math.radians(fov) / 2) * far
    for i in range(5):
        k = i / 4
        d = far * (1 - 0.6 * k)
        out.append((secs * k, go(fwd, far - d), quat, min(100.0, 2 * math.degrees(math.atan(size / d)))))
    return out


class Places:
    """Where things are in the game right now, for look-at targets and car cameras."""
    SETTLE = 0.10                       # s: a target's smoothing

    def __init__(self, director):
        self.d = director
        self._last = {}

    def car(self, who, t):
        link = self.d._link()
        if who == PLAYER_CAR:
            return link.vehicle_frame() if link else None
        row = self.d.actors_now.get(who)
        if row is not None and row.state == camlink.ALIVE:
            ax = list(row.axes)
            return tuple(row.pos), (tuple(ax[0:3]), tuple(ax[3:6]), tuple(ax[6:9]))
        a = self.d.scene.actor(who)
        if a is None:
            return None
        return scene.frame_of(*self.d.scene.place_of(a, self.d.scene.game_time(t)))

    def point(self, who, t):
        if who not in (PLAYER, PLAYER_CAR):
            a = self.d.scene.actor(who)
            if a is None:
                return None
            p, _ = self.d.scene.place_of(a, self.d.scene.game_time(t))
            return (p[0], p[1], p[2] + {"ped": 0.0, "vehicle": 0.1, "prop": 0.3}[a.kind])
        link = self.d._link()
        if link is None:
            return None
        g, now = link.game, time.perf_counter()
        if g.in_vehicle:
            ahead = max(0.0, min(0.1, now - g.game_t))
            p = tuple(x + v * ahead for x, v in zip(g.veh_pos, g.veh_vel))
        else:
            p = tuple(g.ped_pos)
        was = self._last.get(who)
        if was is not None and 0 <= now - was[0] < 0.3 and math.dist(was[1], p) < 8.0:
            dt = now - was[0]
            v = g.veh_vel if g.in_vehicle else (0.0, 0.0, 0.0)
            k = 1.0 - math.exp(-dt / self.SETTLE)
            p = tuple(o + vv * dt + (n - o - vv * dt) * k for o, n, vv in zip(was[1], p, v))
        self._last[who] = (now, p)
        return p


# what the camera mod waits for (camlink.REASONS), in the user's words
WAITS = {3: "Load into story mode first",
         4: "A cutscene is playing: the scene's camera comes after it",
         7: "A mission or the game has the camera. Just loaded in? Drive or walk a little"}


class Director:
    def __init__(self, get_link, autosave=True):
        self._get_link = get_link
        self.lock = threading.RLock()
        self.scene = scene.Scene()
        self.places = Places(self)
        self.file = None                  # where the scene is saved
        self.dirty = False
        self.message = ""
        self._waits = None                # since when the game keeps its own camera
        self.playhead = 0.0
        self.playing = False
        self.loop = False
        self.showing = False              # the scene's camera is on screen
        self.driving = False              # one of our cameras is
        self.armed = False                # the Synthesizer was opened: the phone shows Key
        self.in_game = False              # the scene's cast is in the game (from when the editor opens)
        self.phone = False                # the phone films: the cast plays, the camera stays the phone's
        self.clean = True                 # no minimap and the like while our camera shows
        self.current = None               # the clip new keys go to (its id)
        self.on_end = None                # called when playback reaches the end
        self.hold = None                  # an export has the camera: a function (link, now) for each tick
        self.even = False                 # no darkened screen edges (the views of a 360 picture have to match)
        # flying
        self.free = None                  # {pos, vel, yaw, pitch, roll, fov, look: [dyaw, dpitch]}
        self.speed = 5.0
        self.ramp = 1.2                   # s until a held key flies at full speed
        self._move, self._look, self._pace, self._held = (0.0, 0.0, 0.0), (0.0, 0.0, 0.0), 1.0, 0.0
        # the mod's answers
        self.actors_now = {}
        self.state_now = None
        self.take = None                  # a drive being recorded: {t0, at, rows, kind, model, config}
        self._jump, self._epoch = 1, 1
        self._shown = None                # (clip index, t) of the camera last sent
        self._undo, self._redo, self._tag = [], [], None
        self._autosave, self._saved_at = autosave, 0.0
        self._last = time.perf_counter()
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True, name="g6l-director")
        if autosave:
            self._recover()
        self._thread.start()

    # ---------------------------------------------------------- helpers
    def _link(self):
        link = self._get_link()
        if link is None or link.lost or not link.module_alive():
            return None
        return link

    def waiting(self) -> str:
        """Why the scene's camera isn't on screen though it should be, or ""."""
        link = self._link()
        g = link.game if link is not None and self.driving else None
        if g is None or g.state != 2 or g.reason not in WAITS:
            self._waits = None
            return ""
        now = time.monotonic()
        self._waits = self._waits or now
        return WAITS[g.reason] if now - self._waits > 0.6 else ""      # not for the moment a change takes

    def say(self, text):
        self.message = text

    def close(self):
        self._stop.set()
        if self._thread.is_alive() and threading.current_thread() is not self._thread:
            self._thread.join(timeout=1.0)
        with self.lock:
            self._store_autosave()
            link = self._link()
            if link is not None:
                try:
                    link.send_scene(None)
                    if self.driving:
                        link.send_pose(None)
                except Exception:
                    pass
            self.driving = False

    # ---------------------------------------------------------- editing
    @contextmanager
    def edit(self, tag=None):
        """Changes to the scene, one step of undo. The same tag again within a
        second (a slider being dragged) stays the same step."""
        with self.lock:
            before = json.dumps(self.scene.to_dict())
            now = time.monotonic()
            yield self.scene
            self.scene.touch()
            if json.dumps(self.scene.to_dict()) == before:
                return
            same = tag is not None and self._tag is not None and self._tag[0] == tag and now - self._tag[1] < 1.0
            if not same:
                self._undo.append(before)
                del self._undo[:-UNDO_DEPTH]
            self._tag = (tag, now) if tag is not None else None
            self._redo.clear()
            self.dirty = True
            if not self.playing and self.take is None:
                self.playhead = min(self.playhead, self.scene.duration)
                self._jump += 1

    def _swap(self, a, b):
        with self.lock:
            if not a:
                return False
            b.append(json.dumps(self.scene.to_dict()))
            self.scene = scene.Scene.from_dict(json.loads(a.pop()))
            self._tag, self.dirty = None, True
            self.playhead = min(self.playhead, self.scene.duration)
            self._jump += 1
            return True

    def undo(self):
        return self._swap(self._undo, self._redo)

    def redo(self):
        return self._swap(self._redo, self._undo)

    @property
    def can_undo(self):
        return bool(self._undo)

    @property
    def can_redo(self):
        return bool(self._redo)

    # ---------------------------------------------------------- the view on screen
    def capture(self, space="world", car=PLAYER_CAR):
        """The camera on screen: (pos, quat, fov) in `space`, or None (said why)."""
        link = self._link()
        if link is None:
            self.say("Connect to the game first.")
            return None
        if self.free is not None and self.driving:
            f = self.free                 # exactly the view you fly, not what the screen shows a moment later
            got = tuple(f["pos"]), geom.q_from_angles(f["pitch"], f["roll"], f["yaw"]), f["fov"]
        else:
            got = link.shown_camera()
        if got is None:
            self.say("The game's camera can't be read right now (a menu or loading?).")
            return None
        pos, quat, fov = got
        if space == "car":
            frame = self.places.car(car, self.playhead)
            if frame is None:
                self.say("This shot rides on a car: get in one first.")
                return None
            pos, quat = scene.to_car(frame, pos, quat)
        return pos, quat, fov

    def key(self) -> bool:
        """Keeps the view on screen as a keyframe (the K key, and the phone's
        Key button): in the clip at the playhead at that moment, or at the end
        of the scene two seconds after its last one."""
        with self.lock:
            if self.playing:
                self.pause()
            s, end = self.scene, self.scene.duration
            at_end = self.playhead >= end - 0.05
            got = s.at(self.playhead)
            clip = s.clips[got[0]] if got else None
            if clip is not None and at_end:
                clip = s.clips[-1]
            view = self.capture(clip.space, clip.car) if clip else self.capture()
            if view is None:
                return False
            with self.edit():
                # one view so far: the second one makes it a move
                if clip is None or len(clip.keys) == 1 or at_end:
                    if clip is not None and len(clip.keys) > 1:
                        clip.cut_out = clip.end_of_keys()
                    clip, key = s.add_view(*view, clip=clip)
                else:
                    at = clip.cut_in + clip.warp().material(got[1])
                    clip, key = s.add_view(*view, clip=clip, at=at)
            self.current = clip.id
            self.playhead = s.start_of(clip.id) + clip.warp().time(min(key.t, clip.cut_out) - clip.cut_in)
            n = clip.keys.index(key) + 1
            self.say(f"Keyframe {n} in {clip.name}. Move the camera and press K again." if n == len(clip.keys)
                     else f"Keyframe {n} in {clip.name}.")
            return True

    def new_shot(self, view=None, space="world", car=PLAYER_CAR, name=None):
        """The view on screen as a new clip after the one at the playhead."""
        with self.lock:
            view = view or self.capture(space, car)
            if view is None:
                return None
            got = self.scene.at(self.playhead)
            with self.edit() as s:
                clip, _ = s.add_view(*view, space=space, car=car)
                if name:
                    clip.name = name
                if got is not None:
                    s.move_clip(clip, got[0] + 1)
            self._go_to(clip)
            return clip

    def _go_to(self, clip):
        self.current = clip.id
        self.playhead = self.scene.start_of(clip.id)
        self._jump += 1

    def mount_shot(self, name, car=PLAYER_CAR):
        """A new clip riding on a part of a car."""
        link = self._link()
        eye, box = camlink.DEFAULT_EYE, None
        if car == PLAYER_CAR:
            if link is None or link.vehicle_frame() is None:
                self.say("Get in a car first, or pick one from the scene.")
                return None
            eye = link._eye()
            box = tuple(self.state_now.veh_box) if self.state_now is not None else None
        elif car in self.actors_now:
            box = tuple(self.actors_now[car].bounds)
        clip = self.new_shot(mount_view(name, box, eye), "car", car, name)
        if clip:
            self.show()
        return clip

    def move_shot(self, name):
        """A new clip with a ready-made move from the view on screen."""
        view = self.capture()
        if view is None:
            return None
        aim = self.aim()
        target = aim if aim else tuple(p + f * 8.0 for p, f in zip(view[0], _forward(view[1])))
        with self.lock:
            got = self.scene.at(self.playhead)
            with self.edit() as s:
                clip = None
                for t, pos, quat, fov in camera_move(name, *view, target):
                    clip, _ = s.add_view(pos, quat, fov, clip=clip, at=t)
                clip.name = name
                if got is not None:
                    s.move_clip(clip, got[0] + 1)
            self._go_to(clip)
            self.show()
            return clip

    def aim(self):
        """What the camera on screen looks at (the ground or a wall), or None."""
        st = self.state_now
        return tuple(st.aim_pos) if st is not None and st.aim_hit else None

    # ---------------------------------------------------------- the cast
    def drop_point(self):
        """Where a new actor goes: what the camera looks at, else in front of the player. (pos, heading)."""
        link = self._link()
        if link is None:
            return None
        view = link.shown_camera()
        aim = self.aim()
        if view is None:
            return None
        pos, quat, _ = view
        heading = geom.heading_of(_forward(quat))
        if aim is not None and math.dist(aim, pos) < 60.0:
            return aim, heading
        p = tuple(link.game.ped_pos)
        f = (-math.sin(heading), math.cos(heading))
        return (p[0] + f[0] * 5, p[1] + f[1] * 5, p[2] - 0.9), heading

    def free_spot(self, pos, heading, kind):
        """The place nearest to pos, to the side as the camera sees it, where a new
        one doesn't stand in anything of the scene or the player's car."""
        def reach(box, other):
            return max(0.3, *(abs(v) for v in (box[0], box[1], box[3], box[4]))) if box and any(box) else ROOM[other]
        taken, t = [], self.scene.game_time(self.playhead)
        for a in self.scene.actors:
            now = self.actors_now.get(a.id)
            taken.append((self.scene.place_of(a, t)[0], reach(tuple(now.bounds) if now is not None else None, a.kind)))
        link = self._link()
        if link is not None:
            g, st = link.game, self.state_now
            if g.in_vehicle:
                taken.append((tuple(g.veh_pos), reach(tuple(st.veh_box) if st is not None else None, "vehicle")))
            else:
                taken.append((tuple(g.ped_pos), ROOM["ped"]))
        across = (math.cos(heading), math.sin(heading))
        for i in range(120):
            off = (i + 1) // 2 * 0.25 * (1 if i % 2 else -1)
            p = (pos[0] + across[0] * off, pos[1] + across[1] * off, pos[2])
            if all(math.hypot(p[0] - q[0], p[1] - q[1]) > r + ROOM[kind] or abs(p[2] - q[2]) > 4.0 for q, r in taken):
                return p
        return pos

    def add_actor(self, kind, model, name, config=(0, 0), act=None):
        with self.lock:
            at = self.drop_point()
            if at is None:
                self.say("Connect to the game first: things are put where the camera looks.")
                return None
            (x, y, z), heading = at
            if len(self.scene.actors) >= camlink.SCENE_MAX:
                self.say(f"A scene holds {camlink.SCENE_MAX} props, people and cars.")
                return None
            x, y, z = self.free_spot((x, y, z), heading, kind)
            z += {"ped": 1.0, "vehicle": 0.6, "prop": 0.0}[kind]
            with self.edit() as s:
                a = s.add_actor(kind, model, name, (x, y, z), geom.wrap(heading + (math.pi if kind == "ped" else 0.0)),
                                config)
                if act is not None:
                    a.acts.append(act)
            self.in_game = True
            self.say(f"{name} added.")
            return a

    def start_take(self) -> bool:
        """Records how you drive (or walk) from now on; the scene plays along."""
        with self.lock:
            link, st = self._link(), self.state_now
            if link is None or st is None:
                self.say("Connect to the game first.")
                return False
            driving = bool(link.game.in_vehicle)
            model = st.veh_model if driving else st.ped_model
            if not model:
                self.say("Your car can't be read right now. Try again in a moment.")
                return False
            self.release()
            now = time.perf_counter()
            self.take = {"t0": now, "at": self.playhead, "rows": [], "kind": "vehicle" if driving else "ped",
                         "model": f"{model:016x}", "config": (st.veh_config, st.veh_config2) if driving else (0, 0)}
            self._start_clock(now)
            self.say("Recording your drive. Press Stop when you're done." if driving
                     else "Recording your walk. Press Stop when you're done.")
            return True

    def stop_take(self, name=None):
        with self.lock:
            t, self.take = self.take, None
            self.playing = False
            if t is None:
                return None
            self.playhead = t["at"]
            self._jump += 1
            if len(t["rows"]) < 5:
                self.say("Too short to keep.")
                return None
            with self.edit() as s:
                n = sum(1 for a in s.actors if a.path) + 1
                a = s.add_actor(t["kind"], t["model"], name or f"{'Drive' if t['kind'] == 'vehicle' else 'Walk'} {n}",
                                t["rows"][0][1:4], t["rows"][0][4], t["config"])
                a.path, a.path_at = t["rows"], s.game_time(t["at"])
            self.say(f"{a.name} is in the scene. Now film it.")
            return a

    def _sample_take(self, link, now):
        t, g = self.take, link.game
        if t["kind"] == "vehicle" and not g.in_vehicle:
            self.stop_take()
            return
        s = now - t["t0"]
        if t["rows"] and s - t["rows"][-1][0] < 0.045:
            return
        if t["kind"] == "vehicle":
            p, h = tuple(g.veh_pos), geom.heading_of(tuple(g.veh_axes)[3:6])
        else:
            p = tuple(g.ped_pos)
            last = t["rows"][-1] if t["rows"] else None
            far = last is not None and math.hypot(p[0] - last[1], p[1] - last[2]) > 0.02
            h = geom.heading_of((p[0] - last[1], p[1] - last[2])) if far else (last[4] if last else 0.0)
        t["rows"].append([round(s, 4)] + [round(v, 4) for v in p] + [round(h, 5)])
        if s > 600:
            self.stop_take()

    # ---------------------------------------------------------- playing
    def _start_clock(self, now):
        self.playing = True
        self._last = now
        self._jump += 1
        self._epoch += 1

    def play(self):
        with self.lock:
            if self.take is not None:
                return self.stop_take()
            if self.scene.duration <= 0:
                self.say("Nothing to play yet. Find a view and press K, or add a shot from the left.")
                return None
            if self.playhead >= self.scene.duration - 0.02:
                self.playhead = 0.0
            self.free = None
            if not self.phone:
                self.show()
            self._start_clock(time.perf_counter())

    def pause(self):
        with self.lock:
            self.playing = False
            self._jump += 1

    def toggle(self):
        if self.take is not None:
            self.stop_take()
        elif self.playing:
            self.pause()
        else:
            self.play()

    def seek(self, t: float, show=True):
        with self.lock:
            if self.take is not None:
                return
            self.playhead = max(0.0, min(self.scene.duration, float(t)))
            self._jump += 1
            if show and self.scene.clips and not self.phone:
                self.free = None
                self.show()

    def show(self):
        """The scene's camera is on screen."""
        with self.lock:
            if self.scene.clips:
                self.showing, self.free = True, None

    def release(self):
        """The camera goes back to the phone, or to the game."""
        with self.lock:
            self.playing = self.showing = False
            self.free = None

    # ---------------------------------------------------------- flying
    def steer(self, move, look=(0.0, 0.0, 0.0), pace=1.0):
        """Keys held right now: move (right, forward, up), look (turn right,
        tilt up, roll right), each -1..1, and pace (Shift / Ctrl). The first
        one takes the camera from wherever it is."""
        with self.lock:
            self._move = tuple(max(-1.0, min(1.0, float(v))) for v in move)
            self._look = tuple(max(-1.0, min(1.0, float(v))) for v in (tuple(look) + (0.0, 0.0, 0.0))[:3])
            self._pace = pace
            if any(self._move) or any(self._look):
                self.fly()

    def look(self, right_deg, up_deg):
        """Mouse look."""
        with self.lock:
            if self.fly():
                self.free["look"][0] -= math.radians(right_deg)
                self.free["look"][1] += math.radians(up_deg)

    def zoom(self, steps):
        with self.lock:
            if self.fly():
                f = self.free
                f["fov"] = max(scene.FOV_LIMITS[0], min(scene.FOV_LIMITS[1], f["fov"] * 0.94 ** steps))

    def set_speed(self, v):
        self.speed = max(SPEED_LIMITS[0], min(SPEED_LIMITS[1], float(v)))

    def fly(self) -> bool:
        """You have the camera, from the view that is on screen now."""
        with self.lock:
            if self.free is not None:
                return True
            if self.take is not None or self.hold is not None:
                return False
            view = None
            if self.showing and self.scene.clips:
                pose = self.scene.camera(self.playhead, self.places)
                if pose is not None:
                    view = pose.pos, pose.quat, pose.fov
                    if pose.space == "car":
                        frame = self.places.car(pose.car, self.playhead)
                        view = (*scene.to_world(frame, *view[:2]), pose.fov) if frame else None
            if self._link() is None or (view is None and (view := self.capture()) is None):
                self.say("Connect to the game first.")
                return False
            self.playing = self.showing = False
            pitch, roll, yaw = geom.q_angles(view[1])
            self.free = {"pos": list(view[0]), "vel": [0.0] * 3, "yaw": yaw, "pitch": pitch, "roll": roll,
                         "fov": max(scene.FOV_LIMITS[0], min(scene.FOV_LIMITS[1], view[2])), "look": [0.0, 0.0]}
            return True

    def level(self):
        with self.lock:
            if self.fly():
                self.free["roll"] = 0.0

    def _fly(self, dt):
        f = self.free
        held = any(self._move)
        self._held = self._held + dt if held else 0.0
        pace = self.speed * self._pace
        if self.ramp > 0.01:
            pace *= RAMP_FROM + (1 - RAMP_FROM) * geom.smoothstep(self._held / self.ramp)
        k = 1.0 - math.exp(-dt / LOOK_GLIDE)
        dy, dp = f["look"][0] * k, f["look"][1] * k
        f["look"] = [f["look"][0] - dy, f["look"][1] - dp]
        # a long lens turns slower
        turn = min(1.0, f["fov"] / 50.0)
        f["yaw"] = geom.wrap(f["yaw"] + dy - math.radians(TURN[0]) * self._look[0] * turn * dt)
        limit = math.radians(88)
        f["pitch"] = max(-limit, min(limit, f["pitch"] + dp + math.radians(TURN[1]) * self._look[1] * turn * dt))
        f["roll"] = geom.wrap(f["roll"] + math.radians(40) * self._look[2] * dt)
        right, fwd, _ = geom.basis_of(f["pitch"], 0.0, f["yaw"])
        mx, my, mz = self._move
        n = max(1.0, math.sqrt(mx * mx + my * my + mz * mz))
        want = [(right[i] * mx + fwd[i] * my + (mz if i == 2 else 0.0)) * pace / n for i in range(3)]
        k = 1.0 - math.exp(-dt / GLIDE)
        f["vel"] = [v + (w - v) * k for v, w in zip(f["vel"], want)]
        f["pos"] = [p + v * dt for p, v in zip(f["pos"], f["vel"])]

    # ---------------------------------------------------------- files
    def new(self):
        with self.lock:
            self.release()
            self.scene, self.file, self.dirty = scene.Scene(), None, False
            self.playhead, self.current = 0.0, None
            self._undo.clear()
            self._redo.clear()

    def save(self, name=None):
        with self.lock:
            if name and scene.safe_name(name) != self.scene.name:
                self.scene.name, self.file = scene.safe_name(name), None
            self.file = scene.save(self.scene, self.file)
            self.dirty = False
            self.say(f"Saved {self.file.stem}.")
            return self.file

    def open(self, path):
        with self.lock:
            try:
                s = scene.load(path)
            except (OSError, ValueError, KeyError, TypeError) as error:
                self.say(f"{path.stem} can't be opened: {error}.")
                return False
            self.new()
            self.scene, self.file = s, path
            self.say(f"Opened {s.name}.")
            return True

    def _autosave_file(self):
        return scene.folder().parent / "scene-autosave.json"

    def _store_autosave(self):
        if not self._autosave or not (self.dirty or self._autosave_file().is_file()):
            return
        try:
            if self.dirty:
                scene.save(self.scene, self._autosave_file())
            else:
                self._autosave_file().unlink()
        except OSError:
            pass

    def _recover(self):
        """The unsaved scene of the last time."""
        f = self._autosave_file()
        try:
            if f.is_file():
                self.scene = scene.load(f)
                self.dirty = True
                self.say("Your unsaved scene from last time is back.")
        except (OSError, ValueError, KeyError, TypeError):
            pass

    # ---------------------------------------------------------- the loop
    def _run(self):
        period = 1.0 / TICK_HZ
        next_at = time.perf_counter()
        errors = 0
        while not self._stop.is_set():
            next_at += period
            wait = next_at - time.perf_counter()
            if wait < -0.1:
                next_at, wait = time.perf_counter(), 0.0
            if self._stop.wait(max(0.0, wait)):
                break
            try:
                with self.lock:
                    self.tick(time.perf_counter())
            except Exception as error:         # keep going, say it once
                errors += 1
                if errors < 4:
                    import traceback
                    traceback.print_exc()
                    self.say(f"Something went wrong: {error}")

    def tick(self, now):
        dt = max(0.0, min(0.25, now - self._last))
        self._last = now
        ended = False
        if self.playing:
            self.playhead += dt
            end = self.scene.duration
            if self.take is None and self.playhead >= end:
                if self.loop and end > 0:
                    self.playhead = 0.0
                    self._jump += 1
                    self._epoch += 1
                else:
                    self.playhead, self.playing, ended = end, False, True
                    self._jump += 1
        if self._autosave and self.dirty and now - self._saved_at > 5.0:
            self._saved_at = now
            self._store_autosave()
        link = self._link()
        if link is None:
            self.driving, self.actors_now, self.state_now = False, {}, None
            if self.take is not None:
                self.stop_take()
        else:
            got = link.read_scene()
            if got is not None:
                self.state_now, self.actors_now = got
            if self.take is not None:
                self._sample_take(link, now)
            if self.hold is not None:
                self.hold(link, now)
            else:
                self.send(link, dt)
        if ended and self.on_end is not None:
            self.on_end()

    def send(self, link, dt):
        """The camera and the cast at the playhead."""
        pose = self.scene.camera(self.playhead, self.places) if self.showing else None
        ride = pose.car if pose is not None and pose.space == "car" else 0
        self.send_cast(link, self.playing, ride)
        if pose is not None:
            self.send_pose(link, pose)
        elif self.free is not None:
            self._fly(dt)
            f = self.free
            quat = geom.q_from_angles(f["pitch"], f["roll"], f["yaw"])
            self.driving = bool(link.send_raw("world", tuple(f["pos"]), quat, f["fov"], cut=self._shown != "free"))
            self._shown = "free"
        elif self.driving:
            self.driving, self._shown = False, None
            link.send_pose(None)

    def send_pose(self, link, pose):
        i = self.scene.at(self.playhead)[0]
        was = self._shown
        cut = not isinstance(was, tuple) or abs(self.playhead - was[1]) > 0.3 or (
            i != was[0] and self.scene.clips[max(i, was[0])].into in (scene.CUT, scene.FADE))
        self._shown = (i, self.playhead)
        self.driving = bool(link.send_raw(pose.space, pose.pos, pose.quat, pose.fov, cut=cut,
                                          ride=pose.car if pose.space == "car" else 0))

    def wants(self, moving: bool):
        """The cast at the playhead, as the camera mod takes it."""
        out = []
        for p in self.scene.cast(self.playhead):
            a = p.actor
            go = moving and p.moving
            flags = camlink.W_VISIBLE | (camlink.W_MOVING if go else 0)
            w = dict(id=a.id, kind=camlink.KINDS[a.kind], model=int(a.model, 16), config=a.config[0],
                     config2=a.config[1], jump=self._jump & 0x7FFFFFFF, pos=p.pos, heading=p.heading,
                     vel=p.vel if go else (0.0, 0.0, 0.0), anim_dict=0, anim_clip=0, anim_serial=0, anim_rate=1.0,
                     retry=0)
            if p.act is not None:
                flags |= (camlink.W_LOOP if p.act.loop else 0) | (camlink.W_UPPER if p.act.upper else 0)
                w.update(anim_dict=p.act.dict, anim_clip=p.act.clip,
                         anim_serial=(self._epoch * 256 + p.act_index) & 0x7FFFFFFF)
            w["flags"] = flags
            out.append(w)
        return out

    def send_cast(self, link, moving, ride=0, time_scale=None):
        w = self.scene.world
        busy = (self.in_game and (self.scene.actors or w != scene.World()) or time_scale is not None
                or self.clean and (self.showing or self.free is not None or self.hold is not None))
        if not busy:
            if getattr(self, "_cast_on", False):
                self._cast_on = False
                link.send_scene(None)
            return
        self._cast_on = True
        if time_scale is None:
            time_scale = self.scene.game_speed(self.playhead) if self.playing and w.slow_game else -1.0
        link.send_scene(self.wants(moving) if self.in_game else [], time_scale=time_scale,
                        clock=-1 if w.clock is None else int(w.clock) % 1440, weather=int(w.weather),
                        freeze_clock=w.clock is not None and w.hold_clock, cam_target=max(0, ride),
                        traffic=-1.0 if w.traffic is None else float(w.traffic), hide_hud=self.clean, even=self.even)
