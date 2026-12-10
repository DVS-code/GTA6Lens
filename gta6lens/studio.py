# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""The Studio: the Synthesizer's deck and Takes, driven on one thread.

Sixty times a second it:
  * moves the playhead and, while the deck runs, shows its camera (the
    sequence's shots; with no shots there, the take's own recorded camera);
  * while recording a take, reads what the camera mod captured;
  * while a take is on stage, tells the mod where everything should be now.

The phone's camera (server.py) steps aside while the Studio drives
(`driving`). Everything the window calls is thread-safe.
"""
from __future__ import annotations

import threading
import time

from . import camlink, geom, synth, takes

TICK_HZ = 60.0
READY_TIMEOUT = 8.0           # seconds to wait for the stand-ins after a Reset
HOLD_REFRESH = 0.1            # seconds between target writes while holding

# take stage states
OFF, PREPARING, READY, PLAYING = "off", "preparing", "ready", "playing"


class Studio:
    def __init__(self, get_link):
        self._get_link = get_link
        self._lock = threading.RLock()
        self.deck = synth.Deck()
        self.new_space = "world"          # the space of a first shot
        self.message = ""
        self.driving = False              # our camera is on screen
        self.armed = False                # the Synthesizer page was opened (the phone shows Key)
        self.capture_while_staged = False # diagnostics: keep capturing while a take plays
        # takes
        self.take: takes.Take | None = None
        self.recorder: takes.Recorder | None = None
        self.stage = OFF
        self._cmd = 0
        self._stage_t = 0.0               # take time held while not playing
        self._ready_wait = 0.0
        self._play_after_ready = False
        self._last_hold_write = 0.0
        self.report = {}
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
            if link is not None:
                try:
                    if self.stage != OFF or self.recorder is not None:
                        link.write_scene(camlink.SM_OFF, False, self._cmd, time.perf_counter(), None, [])
                    if self.driving:
                        link.send_pose(None)
                except Exception:
                    pass

    # ---------------------------------------------------------- the deck
    def key(self) -> bool:
        """The camera on screen becomes a key at the playhead."""
        with self._lock:
            link = self._link()
            if link is None:
                self._say("Start the game with GTA6Lens first: the camera mod isn't answering.")
                return False
            cam = link.shown_camera()
            if cam is None:
                self._say("The game's camera isn't readable right now (loading or a menu?).")
                return False
            pos, quat, fov = cam
            space = self.deck.space_for_key(self.new_space)
            if space == "car":
                vf = link.vehicle_frame()
                if vf is None:
                    self._say("This shot rides on a vehicle: get in one, or press + Shot for a world shot.")
                    return False
                pos, quat = to_car(vf, pos, quat)
            self.deck.add_key(pos, quat, fov, space)
            si, ki = self.deck.selected
            self._say(f"Key {ki + 1} in {self.deck.seq.shots[si].name}. Next key at "
                      f"{self.deck.playhead:.1f} s.")
            return True

    def recapture_selected(self) -> bool:
        """The selected key takes the camera on screen."""
        with self._lock:
            sel = self.deck.selected
            link = self._link()
            if sel is None or link is None:
                return False
            si, ki = sel
            shot = self.deck.seq.shots[si]
            cam = link.shown_camera()
            if cam is None:
                return False
            pos, quat, fov = cam
            if shot.space == "car":
                vf = link.vehicle_frame()
                if vf is None:
                    self._say("This shot rides on a vehicle: get in one first.")
                    return False
                pos, quat = to_car(vf, pos, quat)
            self.deck.update_key(si, ki, pos=pos, quat=quat, fov=fov)
            return True

    def play_toggle(self):
        with self._lock:
            now = time.perf_counter()
            if self.deck.playing:
                self.deck.pause(now)
                return
            if self.deck.duration <= 0:
                self._say("Nothing to play yet: press Key to add camera keys, or load a take.")
                return
            if self.take is not None and self.stage != READY:
                # the scene first goes to where the playhead is
                t = 0.0 if self.deck.playhead >= self.deck.duration - 1e-3 else self.deck.playhead
                self.deck.seek(t, now, preview=False)
                self._prepare(t, then_play=True)
                return
            self.deck.play(now)
            if self.take is not None:
                self.stage = PLAYING

    def stop(self):
        """Back to the start: the camera returns to the phone or the game, a
        take on stage goes back to its first frame."""
        with self._lock:
            self.deck.stop()
            self._play_after_ready = False
            if self.take is not None and self.stage != OFF:
                self._prepare(0.0)

    def seek(self, t: float):
        with self._lock:
            now = time.perf_counter()
            self.deck.seek(t, now)
            if self.take is not None and self.stage in (READY, PLAYING) and not self.deck.playing:
                self._stage_t = min(self.deck.playhead, self.take.duration)

    def edit(self, fn, *args, **kw):
        """Runs a deck edit under the lock (the window's way in)."""
        with self._lock:
            return fn(*args, **kw)

    def new_sequence(self):
        with self._lock:
            self.deck.load(synth.Sequence(name="Untitled"))
            self._apply_take_length()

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
            if seq.take:
                self.attach_take(seq.take, quiet=True)
            else:
                self.detach_take()
            self._say(f"Opened {seq.name}.")
            return True

    # ---------------------------------------------------------- takes
    def record_toggle(self) -> bool:
        """One press starts a take, the next stops and saves it. Returns
        whether it is recording now."""
        with self._lock:
            if self.recorder is not None:
                self._finish_recording()
                return False
            link = self._link()
            if link is None:
                self._say("Start the game with GTA6Lens first: the camera mod isn't answering.")
                return False
            if not link.scene_supported:
                self._say("The camera mod in the game is older than this GTA6Lens: restart the game "
                          "with GTA6Lens to load the new one.")
                return False
            if self.stage != OFF:
                self._release_stage(link)
            self.recorder = takes.Recorder(takes.unique_name("Take"))
            link.write_scene(camlink.SM_OFF, True, self._cmd, time.perf_counter(), None, [],
                             takes.RADIUS)
            self._say("Recording the scene. Press Record again to stop.")
            return True

    def _finish_recording(self):
        rec, self.recorder = self.recorder, None
        link = self._link()
        if link is not None:
            try:
                link.write_scene(camlink.SM_OFF, False, self._cmd, time.perf_counter(), None, [])
            except Exception:
                pass
        take = rec.finish()
        if take.frames < 2:
            self._say("The take was too short to keep (nothing was captured).")
            return
        path = takes.save(take)
        c = take.counts()
        self._say(f"Saved {path.name[:-len(takes.SUFFIX)]}: {take.duration:.1f} s, "
                  f"{c['vehicle']} vehicles, {c['ped']} people. Press Reset to stage it.")
        self.attach_take(take.name, quiet=True, loaded=take)

    def attach_take(self, name: str, quiet=False, loaded: takes.Take | None = None) -> bool:
        with self._lock:
            try:
                take = loaded or takes.load(takes.path_of(name))
            except Exception as error:
                self._say(f"Couldn't open the take {name}: {error}")
                return False
            link = self._link()
            if self.stage != OFF and link is not None:
                self._release_stage(link)
            self.take = take
            self.deck.seq.take = take.name
            self._apply_take_length()
            if not quiet:
                self._say(f"{take.name} is on the timeline. Press Reset to put the world back to its start.")
            return True

    def detach_take(self):
        with self._lock:
            link = self._link()
            if self.stage != OFF and link is not None:
                self._release_stage(link)
            self.take = None
            self.deck.seq.take = None
            self._apply_take_length()

    def _apply_take_length(self):
        self.deck.scene_length = self.take.duration if self.take else 0.0

    def reset(self):
        """The world back to the take's first frame."""
        with self._lock:
            if self.take is None:
                self._say("Load or record a take first.")
                return
            self.deck.stop()
            self._prepare(0.0)

    def release_scene(self):
        """The world back to the game: stand-ins removed, traffic and clock back."""
        with self._lock:
            link = self._link()
            if link is not None:
                self._release_stage(link)
            self.deck.stop()

    def _prepare(self, t: float, then_play=False):
        link = self._link()
        if link is None:
            self._say("Start the game with GTA6Lens first: the camera mod isn't answering.")
            return
        if not link.scene_supported:
            self._say("The camera mod in the game is older than this GTA6Lens: restart the game with it.")
            return
        if self.recorder is not None:
            self._finish_recording()
        self._cmd = (self._cmd + 1) & 0xFFFFFFFF or 1
        self._stage_t = t
        self.stage = PREPARING
        self._ready_wait = time.monotonic()
        self._play_after_ready = then_play
        self._write_stage(link, camlink.SM_HOLD, t, time.perf_counter())
        self._say("Setting the scene…")

    def _release_stage(self, link):
        try:
            link.write_scene(camlink.SM_OFF, False, self._cmd, time.perf_counter(), None, [])
        except Exception:
            pass
        self.stage = OFF
        self._play_after_ready = False

    def _write_stage(self, link, mode, t, now):
        tk = self.take
        link.write_scene(mode, self.capture_while_staged, self._cmd, now, tk.clock_at(t),
                         tk.targets_at(t), tk.radius)
        self._last_hold_write = now

    # ---------------------------------------------------------- status
    def status(self) -> dict:
        with self._lock:
            d = self.deck
            rec = self.recorder
            return {
                "playhead": d.playhead if not d.playing else d.time(time.perf_counter()),
                "playing": d.playing, "preview": d.preview, "duration": d.duration,
                "loop": d.seq.loop, "shots": len(d.seq.shots), "name": d.seq.name, "dirty": d.dirty,
                "recording": rec is not None, "rec_seconds": rec.seconds if rec else 0.0,
                "rec_actors": len(rec.take.actors) if rec else 0,
                "take": self.take.name if self.take else None,
                "take_length": self.take.duration if self.take else 0.0,
                "stage": self.stage, "report": dict(self.report),
                "driving": self.driving, "message": self.message,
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
        link = self._link()
        d = self.deck
        d.tick(now)
        if link is None:
            self.driving = False
            if self.recorder is not None:
                self._say("The game went away: the take stopped.")
                self._finish_recording()
            self.stage = OFF                 # the mod went with the game
            return
        t = d.time(now)

        # ---- recording
        if self.recorder is not None:
            if now - self._last_hold_write >= 0.5:      # the mod ignores stale words
                link.write_scene(camlink.SM_OFF, True, self._cmd, now, None, [], takes.RADIUS)
                self._last_hold_write = now
            sc = link.read_scene(with_ents=True)
            if sc is not None:
                self.recorder.add_frame(sc)
                pos, rot, fov = sc["shown"]
                self.recorder.add_camera(sc["t"], (pos, geom.q_from_angles(*rot), fov))
            if self.recorder.seconds >= takes.MAX_SECONDS:
                self._finish_recording()

        # ---- the stage
        if self.take is not None and self.stage != OFF:
            sc = link.read_scene(with_ents=False)
            if sc is not None:
                self.report = {"puppets": sc["puppets"], "pending": sc["pending"], "warn": sc["warn"],
                               "acked": sc["ack"] == self._cmd}
            if self.stage == PREPARING:
                ok = sc is not None and sc["ack"] == self._cmd and sc["pending"] == 0
                late = time.monotonic() - self._ready_wait > READY_TIMEOUT
                if ok or late:
                    self.stage = READY
                    msg = "The scene is set."
                    if late and not ok:
                        msg = "The scene is set, but some of it couldn't be made in time."
                    if sc is not None and sc["warn"] & camlink.W_SPAWN:
                        msg += " Some models couldn't be made and are left out."
                    if sc is not None and sc["warn"] & camlink.W_SEAT:
                        msg += " The player couldn't be seated."
                    self._say(msg)
                    if self._play_after_ready:
                        self._play_after_ready = False
                        d.play(now)
                        self.stage = PLAYING
            if self.stage == PLAYING and not d.playing:
                self.stage = READY
                self._stage_t = min(d.playhead, self.take.duration)
            if self.stage == PLAYING:
                tt = min(t, self.take.duration)
                self._write_stage(link, camlink.SM_PLAY if t < self.take.duration else camlink.SM_HOLD,
                                  tt, now)
            elif now - self._last_hold_write >= HOLD_REFRESH:
                self._write_stage(link, camlink.SM_HOLD, self._stage_t, now)

        # ---- the camera
        pose = None
        if d.engaged:
            p = d.pose_at(t)
            if p is not None:
                pose = (p.space, p.pos, p.quat, p.fov)
            elif self.take is not None and self.stage != OFF:
                cam = self.take.camera_at(min(t, self.take.duration))
                if cam is not None:
                    pose = ("world", cam[0], cam[1], cam[2])
        if pose is not None:
            self.driving = bool(link.send_raw(*pose))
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
