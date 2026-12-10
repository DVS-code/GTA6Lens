# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA6Lens camera rig: turns what the phone sends into camera shots.

The phone sends one message per frame over the /pose WebSocket (see
`read_message`), with named fields only. One-shot commands (recenter, save)
ride along as `ev: [number, name]`; the number changes once per command, so
a command is never lost or applied twice even when messages are dropped.

The server's send loop calls `Rig.step` about 90 times a second and hands
the resulting `Shot` to the camera link. Each step:

  1. turns the phone's look into a rotation (shot.quat_from_euler),
  2. places the camera: a Car View, moved by the stick and saved per view,
     or Freecam, walked by the stick,
  3. sets the lens from the zoom factor (a real lens: tan(fov/2) / zoom),
  4. adds the optional effects: walking, vehicle motion, a neck pivot for
     phones without position tracking, Dynamic Gap Cam,
  5. smooths the result (Stabilization), then adds Handheld Feel on top.

Frame: x right, y up, z forward; +yaw right, +pitch down (see shot.py).
"""
from __future__ import annotations

import json
import math
import os
from pathlib import Path

from .shot import Shot, quat_from_euler

GRAVITY = 9.80665
MPS_TO_MPH = 2.2369362920544

# ---------------------------------------------------------------------------
# Quaternions (x, y, z, w)
# ---------------------------------------------------------------------------


def q_norm(q):
    n = math.sqrt(sum(v * v for v in q))
    return (0.0, 0.0, 0.0, 1.0) if n < 1e-9 else tuple(v / n for v in q)


def q_mul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz)


def q_rotate(q, v):
    """Rotate vector v by quaternion q."""
    x, y, z, w = q
    vx, vy, vz = v
    # t = 2 * cross(q.xyz, v); v' = v + w * t + cross(q.xyz, t)
    tx, ty, tz = 2 * (y * vz - z * vy), 2 * (z * vx - x * vz), 2 * (x * vy - y * vx)
    return (vx + w * tx + y * tz - z * ty,
            vy + w * ty + z * tx - x * tz,
            vz + w * tz + x * ty - y * tx)


def q_slerp(a, b, t):
    a, b = q_norm(a), q_norm(b)
    d = sum(x * y for x, y in zip(a, b))
    if d < 0.0:
        b, d = tuple(-v for v in b), -d
    if d > 0.9995:
        return q_norm(tuple(x + (y - x) * t for x, y in zip(a, b)))
    th = math.acos(min(1.0, d))
    s = math.sin(th)
    wa, wb = math.sin((1 - t) * th) / s, math.sin(t * th) / s
    return tuple(wa * x + wb * y for x, y in zip(a, b))


def heading(q):
    """The level direction a look faces, as a unit (x, z), or None when it
    looks almost straight up or down."""
    fx, _, fz = q_rotate(q, (0.0, 0.0, 1.0))
    n = math.hypot(fx, fz)
    return (fx / n, fz / n) if n > 0.2 else None


def on_heading(v, h):
    """(right, up, forward) along a level heading (x, z) -> frame axes."""
    r, u, f = v
    hx, hz = h if h else (0.0, 1.0)
    return (r * hz + f * hx, u, f * hz - r * hx)


def phone_look(look, level=False):
    """The phone's look [pitch up, yaw left, roll] in degrees (horizon-level,
    yaw since recenter) as a rotation in GTA6Lens's frame."""
    pitch, yaw, roll = look
    return quat_from_euler(-pitch, -math.remainder(yaw, 360.0), 0.0 if level else roll)


def add_offset(shot_pos, quat, offset):
    """Add an effect: offset = ((right, up, forward) metres along the look's
    heading, (pitch, yaw, roll) degrees in the camera's own frame)."""
    move, turn = offset
    pos = shot_pos
    if any(move):
        pos = tuple(p + d for p, d in zip(shot_pos, on_heading(move, heading(quat))))
    if any(turn):
        quat = q_norm(q_mul(quat, quat_from_euler(*turn)))
    return pos, quat


# ---------------------------------------------------------------------------
# The phone's message
# ---------------------------------------------------------------------------

VIEWS = ("passenger", "driver", "window", "bumper", "wheel", "gap")
SMOOTHING = {"off": 0.02, "standard": 0.09, "cinematic": 0.24}     # half-life, s
HANDHELD = {"off": 0.0, "subtle": 1.0, "strong": 2.2}
COMMANDS = ("recenter", "save", "key")    # "key": the Synthesizer's, handled by the server


def _num(v, default, lo=None, hi=None):
    try:
        x = float(v)
    except (TypeError, ValueError):
        return default
    if not math.isfinite(x):
        return default
    if lo is not None:
        x = max(lo, x)
    if hi is not None:
        x = min(hi, x)
    return x


def _vec(v, n, lo, hi, default=None):
    if isinstance(v, (list, tuple)) and len(v) == n:
        return tuple(_num(c, 0.0, lo, hi) for c in v)
    return default


def _choice(v, allowed, default="off"):
    return v if isinstance(v, str) and v in allowed else default


def read_message(data: dict) -> dict:
    """Validate one phone message. Anything odd falls back to a safe value.

      look   [pitch up, yaw left, roll] degrees; level horizon, yaw since recenter
      pos    [x right, y up, z toward you] metres since recenter (AR phones), or null
      live   the phone's orientation is live (or the look is held: Lock, Static Gap)
      mode   "car" (Car View) or "free" (Freecam)
      view   the Car View: one of VIEWS
      zoom   zoom factor, 0.5 .. 8 (1 = the Field of View below)
      lens   Field of View at 1x, degrees
      stick  [right, up, forward], each -1 .. 1
      opts   run, steady, drone, fly, motion, walk, level (booleans),
             smooth (SMOOTHING), handheld (HANDHELD)
      gap    Dynamic Gap Cam: {"start": mph, "out": zoom at top speed}, or null
      ev     [number, command] the latest one-shot command (COMMANDS)
    """
    opts = data.get("opts") if isinstance(data.get("opts"), dict) else {}
    gap = data.get("gap") if isinstance(data.get("gap"), dict) else None
    ev = data.get("ev")
    if not (isinstance(ev, (list, tuple)) and len(ev) == 2 and isinstance(ev[0], int)
            and isinstance(ev[1], str) and ev[1] in COMMANDS):
        ev = None
    return {
        "look": _vec(data.get("look"), 3, -720.0, 720.0, (0.0, 0.0, 0.0)),
        "pos": _vec(data.get("pos"), 3, -20.0, 20.0),
        "live": data.get("live") is not False,
        "free": _choice(data.get("mode"), ("car", "free"), "car") == "free",
        "view": _choice(data.get("view"), VIEWS, "passenger"),
        "zoom": _num(data.get("zoom"), 1.0, 0.5, 8.0),
        "lens": _num(data.get("lens"), 70.0, 40.0, 110.0),
        "stick": _vec(data.get("stick"), 3, -1.0, 1.0, (0.0, 0.0, 0.0)),
        "opts": {k: opts.get(k) is True for k in ("run", "steady", "drone", "fly", "motion", "walk", "level")}
                | {"smooth": _choice(opts.get("smooth"), SMOOTHING), "handheld": _choice(opts.get("handheld"), HANDHELD)},
        "gap": None if gap is None else {"start": _num(gap.get("start"), GAP_START_MPH, 20.0, 200.0),
                                         "out": _num(gap.get("out"), GAP_MAX_OUT, 0.1, 0.95)},
        "ev": tuple(ev) if ev else None,
    }


def lens_fov(zoom, base=70.0):
    """A real lens: the view's width scales by 1 / zoom from `base` degrees
    at 1x, within the 10 .. 120 degrees the camera takes."""
    z = _num(zoom, 1.0)
    if z <= 0:
        z = 1.0
    return max(10.0, min(120.0, math.degrees(2 * math.atan(math.tan(math.radians(base) / 2) / z))))


# ---------------------------------------------------------------------------
# Car View: six mounts on the vehicle, each adjustable and saved
# ---------------------------------------------------------------------------

DEFAULT_DIMS = (1.9, 1.45, 4.6)           # width, height, length (metres)
DEFAULT_SEAT_ACROSS = 0.46                # driver's eye to passenger's eye, metres
EYE_HEIGHT_SHARE = 0.78                   # the seated eye sits at ~78% of the car's height
FRONT_SHARE, REAR_SHARE = 0.56, 0.44      # bumpers ahead of / behind the eye, share of length
MIRRORED = ("window", "wheel")            # sideways moves mirror on the passenger side
CENTRED = ("gap",)                        # stays on the car's centre line
NUDGE_SPEED = 0.6                         # m/s at full stick
NUDGE_ACCEL = 4.0                         # m/s^2: how quickly a nudge gets up to speed


def car_views_path() -> Path:
    base = os.environ.get("LOCALAPPDATA") or str(Path.home())
    return Path(base) / "GTA6Lens" / "car-views.json"


def mount(view, dims=DEFAULT_DIMS, seat_across=DEFAULT_SEAT_ACROSS):
    """Where a Car View sits, from the driver's eye (x right, y up, z forward).
    `seat_across` is the driver's eye to the passenger's eye: its sign says
    which side the passenger sits on."""
    w, h, l = dims
    side = 1.0 if seat_across >= 0 else -1.0
    middle = seat_across / 2                       # the car's centre line
    ground = -EYE_HEIGHT_SHARE * h                 # the road below the eye
    if view == "driver":
        return (0.0, 0.0, 0.0)
    if view == "passenger":
        return (seat_across, -0.03, 0.0)
    if view == "window":                           # an arm out of the passenger window
        return (middle + side * (w / 2 + 0.12), 0.06, 0.22)
    if view == "bumper":                           # just above the front bumper
        return (middle, ground + 0.48, FRONT_SHARE * l + 0.04)
    if view == "wheel":                            # low, beside the front wheel
        return (middle + side * (w / 2 + 0.22), ground + 0.36, 0.30 * l)
    # gap: on a pole behind the car, just above the boot lid
    return (middle, -0.18 * h, -REAR_SHARE * l - 0.35)


def _dims_ok(dims):
    try:
        w, h, l = dims
        return 0.5 <= w <= 5 and 0.3 <= h <= 4 and 1 <= l <= 15
    except (TypeError, ValueError):
        return False


class CarViews:
    """The selected Car View and each view's own adjustment (metres, added
    to its mount), saved to car-views.json when the phone taps SAVE."""

    def __init__(self, path: Path | None = None):
        self.path = Path(path) if path else None
        self.view = "passenger"
        self.saved: dict[str, tuple] = self._load()
        self.offset = list(self.saved.get(self.view, (0.0, 0.0, 0.0)))
        self.vel = [0.0, 0.0, 0.0]
        self.at = None

    def _load(self):
        if not self.path:
            return {}
        try:
            doc = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return {}
        views = doc.get("views") if isinstance(doc, dict) and doc.get("version") == 1 else None
        out = {}
        if isinstance(views, dict):
            for name, v in views.items():
                if name in VIEWS and isinstance(v, list) and len(v) == 3 and all(
                        isinstance(c, (int, float)) and math.isfinite(c) and abs(c) <= 10 for c in v):
                    out[name] = tuple(float(c) for c in v)
        return out

    def _store(self):
        if not self.path:
            return False
        tmp = self.path.with_name(self.path.name + ".tmp")
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            tmp.write_text(json.dumps({"version": 1, "views": {k: list(v) for k, v in sorted(self.saved.items())}},
                                      indent=2) + "\n", encoding="utf-8")
            os.replace(tmp, self.path)
            return True
        except OSError:
            try:
                tmp.unlink()
            except OSError:
                pass
            return False

    def select(self, view):
        if view != self.view:
            self.view = view
            self.revert()

    def revert(self):
        """Back to the saved adjustment (recenter drops unsaved moves)."""
        self.offset = list(self.saved.get(self.view, (0.0, 0.0, 0.0)))
        self.vel = [0.0, 0.0, 0.0]

    def save(self):
        self.saved[self.view] = tuple(self.offset)
        return self._store()

    def pause(self):
        self.vel = [0.0, 0.0, 0.0]
        self.at = None

    def nudge(self, stick, look, now):
        """Move the view with the stick: toward where the camera looks and
        sideways from it; HEIGHT goes straight up."""
        dt = 0.0 if self.at is None else max(0.0, min(0.05, now - self.at))
        self.at = now
        target = on_heading(tuple(s * NUDGE_SPEED for s in stick), heading(look))
        if self.view in CENTRED:
            target = (0.0, target[1], target[2])
        step = NUDGE_ACCEL * dt
        self.vel = [v + max(-step, min(step, t - v)) for v, t in zip(self.vel, target)]
        for i in range(3):
            self.offset[i] = max(-10.0, min(10.0, self.offset[i] + self.vel[i] * dt))

    def position(self, dims, seat_across):
        side = 1.0 if seat_across >= 0 else -1.0
        base = mount(self.view, dims if _dims_ok(dims) else DEFAULT_DIMS, seat_across)
        off = list(self.offset)
        if self.view in MIRRORED:
            off[0] *= side
        return tuple(b + o for b, o in zip(base, off))


# ---------------------------------------------------------------------------
# Freecam walking speed
# ---------------------------------------------------------------------------

WALK_SPEED = 3.5          # m/s at full stick
RUN_SPEED = 9.0
DRONE_SPEED = 10.0
DRONE_RUN_SPEED = 22.0
CLIMB_SHARE = 0.6         # HEIGHT moves at this share of the walking speed
WALK_ACCEL = 14.0         # m/s^2 (the drone glides on its own instead)


def stick_curve(v):
    """Fine control near the centre, full speed at the edge."""
    return v * (0.3 + 0.7 * abs(v))


class Walker:
    """The Freecam velocity from the stick: (right, up, forward) m/s."""

    def __init__(self):
        self.reset()

    def reset(self):
        self.vel = (0.0, 0.0, 0.0)
        self.at = None

    def step(self, stick, now, run=False, drone=False):
        dt = 0.0 if self.at is None else max(0.0, min(0.05, now - self.at))
        self.at = now
        top = (DRONE_RUN_SPEED if run else DRONE_SPEED) if drone else (RUN_SPEED if run else WALK_SPEED)
        target = (stick_curve(stick[0]) * top, stick_curve(stick[1]) * top * CLIMB_SHARE,
                  stick_curve(stick[2]) * top)
        if drone:                                  # camlink adds the drone's glide
            self.vel = target
        else:
            step = WALK_ACCEL * dt
            self.vel = tuple(v + max(-step, min(step, t - v)) for v, t in zip(self.vel, target))
        return self.vel


# ---------------------------------------------------------------------------
# Effects. Each returns ((right, up, forward) m, (pitch, yaw, roll) deg).
# ---------------------------------------------------------------------------

NONE = ((0.0, 0.0, 0.0), (0.0, 0.0, 0.0))


class Gait:
    """Walking FX (Freecam): the head of someone walking at the camera's
    speed -- one dip per step, a side-to-side sway per stride, a little roll
    and nod -- faded in and out with speed."""

    def __init__(self):
        self.reset()

    def reset(self):
        self.phase = 0.0
        self.amount = 0.0
        self.at = None

    @staticmethod
    def cadence(speed):
        """Steps a second for a walking / running speed (m/s)."""
        return max(1.6, min(3.2, 1.6 + 0.35 * speed))

    def step(self, vel, now):
        dt = 0.0 if self.at is None else max(0.0, min(0.05, now - self.at))
        self.at = now
        speed = math.hypot(vel[0], vel[2])
        want = min(1.0, speed / 1.2)
        rate = 4.0 if want > self.amount else 2.5
        self.amount += (want - self.amount) * (1.0 - math.exp(-rate * dt))
        if self.amount < 1e-3:
            self.phase = 0.0
            return NONE
        self.phase = (self.phase + math.pi * self.cadence(max(speed, 0.8)) * dt) % (2 * math.pi)
        step = abs(math.sin(self.phase)) - 2 / math.pi      # one dip per step, mean zero
        stride = math.sin(self.phase)                       # left, right
        lift = 0.012 + 0.008 * min(1.0, speed / 4.0)
        k = self.amount
        return ((0.010 * stride * k, lift * step * k, 0.0),
                (-0.35 * step * k, 0.20 * stride * k, -0.45 * stride * k))


class CarMotion:
    """Motion FX (Car View): the camera sits on a soft mount, so braking
    dips it forward, accelerating pushes it back, corners lean it out and
    bumps shake it. A damped spring per axis driven by the car's felt
    acceleration, plus a speed-dependent road hum."""

    FREQ = 1.6        # Hz, the mount's natural frequency
    DAMPING = 0.55
    GAIN = 0.0035     # metres of travel per m/s^2
    LIMIT = 0.08

    def __init__(self):
        self.reset()

    def reset(self):
        self.x = [0.0, 0.0, 0.0]
        self.v = [0.0, 0.0, 0.0]
        self.t = 0.0
        self.at = None

    def step(self, accel, speed, now):
        dt = 0.0 if self.at is None else max(0.0, min(0.05, now - self.at))
        self.at = now
        self.t += dt
        a = (accel[0], accel[1] - GRAVITY, accel[2]) if accel else (0.0, 0.0, 0.0)
        w = 2 * math.pi * self.FREQ
        n = max(1, int(dt / 0.004) + 1)
        h = dt / n
        for _ in range(n):
            for i in range(3):
                force = -w * w * self.x[i] - 2 * self.DAMPING * w * self.v[i] - a[i] * self.GAIN * w * w
                self.v[i] += force * h
                self.x[i] = max(-self.LIMIT, min(self.LIMIT, self.x[i] + self.v[i] * h))
        hum = min(1.0, (speed or 0.0) / 30.0)
        buzz = (math.sin(self.t * 71.0) + 0.6 * math.sin(self.t * 113.0 + 1.3)) * 0.0011 * hum
        dx, dy, dz = self.x
        return ((dx, dy + buzz, dz * 0.5),
                (dz * 22.0, 0.0, -dx * 26.0))


class Handheld:
    """Handheld Feel: the small, never-repeating movement of a camera held
    in two hands -- slow breathing, a slower sway of the arms and a faint
    tremor -- from sines at unrelated frequencies, eased in and out."""

    # (frequency Hz, pitch deg, yaw deg, roll deg, x m, y m, z m)
    WAVES = ((0.24, 0.22, 0.00, 0.00, 0.000, 0.004, 0.000),
             (0.11, 0.08, 0.26, 0.10, 0.004, 0.000, 0.002),
             (0.173, 0.10, 0.12, 0.14, 0.002, 0.002, 0.000),
             (0.37, 0.05, 0.07, 0.04, 0.001, 0.001, 0.001),
             (4.3, 0.018, 0.014, 0.010, 0.0, 0.0, 0.0),
             (6.7, 0.012, 0.016, 0.008, 0.0, 0.0, 0.0))
    PHASES = (0.0, 1.9, 4.1, 2.7, 0.6, 5.3)

    def __init__(self):
        self.level = "off"
        self.t = 0.0
        self.blend = 0.0
        self.at = None

    def step(self, now):
        target = HANDHELD.get(self.level, 0.0)
        dt = 0.0 if self.at is None else max(0.0, min(0.1, now - self.at))
        self.at = now
        self.t += dt
        self.blend += (target - self.blend) * (1.0 - math.exp(-dt / 0.6))
        if self.blend < 1e-3 and target == 0.0:
            self.blend = 0.0
            return NONE
        rot, pos = [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]
        tau = 2 * math.pi
        for (f, p, y, r, x, h, z), ph in zip(self.WAVES, self.PHASES):
            s = math.sin(tau * f * self.t + ph)
            rot[0] += p * s
            rot[1] += y * math.sin(tau * f * 1.13 * self.t + ph * 1.7)
            rot[2] += r * math.sin(tau * f * 0.91 * self.t + ph * 2.3)
            pos[0] += x * math.sin(tau * f * 1.07 * self.t + ph * 0.7)
            pos[1] += h * s
            pos[2] += z * math.sin(tau * f * 0.83 * self.t + ph * 1.3)
        k = self.blend
        return (tuple(v * k for v in pos), tuple(v * k for v in rot))


NECK = (0.0, -0.08, -0.12)     # the neck behind and below the eyes, metres


def neck_swing(quat):
    """Phones without position tracking: the eye swings around the neck as
    the head turns, instead of turning on the spot."""
    turned = q_rotate(quat, NECK)
    return tuple(n - t for n, t in zip(NECK, turned))


# ---------------------------------------------------------------------------
# Dynamic Gap Cam: the faster the car goes, the wider the GAP lens
# ---------------------------------------------------------------------------

GAP_ZOOM_POINTS = ((100.0, 1.0), (200.0, 0.5), (250.0, 0.3))
GAP_START_MPH = 100.0
GAP_TOP_MPH = 250.0
GAP_MAX_OUT = 0.3
GAP_WIDEST_ZOOM = 0.5           # the widest lens the game camera takes
GAP_MAX_PULL = 6.0              # metres


def gap_speed_factor(mph, points=GAP_ZOOM_POINTS):
    """Zoom multiplier for a speed: a smooth curve through `points`, flat
    before the first and after the last (monotone cubic, no overshoot)."""
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    if mph <= xs[0]:
        return ys[0]
    if mph >= xs[-1]:
        return ys[-1]
    n = len(xs)
    h = [xs[i + 1] - xs[i] for i in range(n - 1)]
    d = [(ys[i + 1] - ys[i]) / h[i] for i in range(n - 1)]
    m = [0.0] * n
    for i in range(1, n - 1):
        if d[i - 1] * d[i] > 0:                        # Fritsch-Carlson
            w1, w2 = 2 * h[i] + h[i - 1], h[i] + 2 * h[i - 1]
            m[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i])
    i = max(k for k in range(n - 1) if xs[k] <= mph)
    t = (mph - xs[i]) / h[i]
    t2, t3 = t * t, t * t * t
    return ((2 * t3 - 3 * t2 + 1) * ys[i] + (t3 - 2 * t2 + t) * h[i] * m[i]
            + (-2 * t3 + 3 * t2) * ys[i + 1] + (t3 - t2) * h[i] * m[i + 1])


def gap_speed_curve(mph, start=GAP_START_MPH, max_out=GAP_MAX_OUT):
    """The zoom multiplier with the phone's settings: the same shape as
    GAP_ZOOM_POINTS, starting at `start` mph and reaching `max_out` at top speed."""
    start = max(20.0, min(200.0, float(start)))
    max_out = max(0.1, min(0.95, float(max_out)))
    if mph <= start:
        return 1.0
    u = GAP_ZOOM_POINTS[0][0] + (mph - start) * (GAP_TOP_MPH - GAP_ZOOM_POINTS[0][0]) / (GAP_TOP_MPH - start)
    depth = (1.0 - gap_speed_factor(u)) / (1.0 - GAP_ZOOM_POINTS[-1][1])
    return 1.0 - depth * (1.0 - max_out)


class GapZoom:
    """Eases the Dynamic Gap Cam zoom so speed changes (and a crash) never
    jump the lens: an exponential follow in log-zoom, ~0.6 s."""

    TIME_CONSTANT = 0.6

    def __init__(self):
        self.reset()

    def reset(self):
        self.value = None
        self.at = None

    def update(self, target, now):
        target = max(0.05, float(target))
        if self.value is None or self.at is None:
            self.value, self.at = target, now
            return self.value
        dt = max(0.0, min(0.25, now - self.at))
        self.at = now
        k = 1.0 - math.exp(-dt / self.TIME_CONSTANT)
        self.value = math.exp(math.log(self.value) + (math.log(target) - math.log(self.value)) * k)
        return self.value


def gap_lens(zoom, lens, car_length):
    """(fov degrees, pull-back metres) for a GAP zoom. Down to 0.5x the lens
    widens; past it the game can't go wider, so the camera backs away along
    its view instead (the car shrinks in the frame the same way)."""
    if zoom >= GAP_WIDEST_ZOOM:
        return lens_fov(zoom, lens), 0.0
    subject = 0.55 * car_length + 0.35          # camera to the middle of the car
    pull = subject * (GAP_WIDEST_ZOOM / max(0.05, zoom) - 1.0)
    return lens_fov(GAP_WIDEST_ZOOM, lens), min(GAP_MAX_PULL, pull)


def pull_back(pos, quat, metres):
    """Move a camera `metres` straight back along where it looks."""
    if metres <= 0.0:
        return pos
    f = q_rotate(quat, (0.0, 0.0, 1.0))
    return tuple(p - d * metres for p, d in zip(pos, f))


# ---------------------------------------------------------------------------
# Stabilization
# ---------------------------------------------------------------------------

class Stabilizer:
    """Smooths the camera: a critically damped spring on the position (it
    settles without overshoot and keeps its momentum through a pan) and an
    eased rotation, both with the same half-life. A new space or a
    Freecam restart snaps instead of gliding across."""

    def __init__(self):
        self.half_life = SMOOTHING["off"]
        self.reset()

    def reset(self):
        self.key = None
        self.pos = None
        self.vel = (0.0, 0.0, 0.0)
        self.quat = None
        self.at = None

    def step(self, key, pos, quat, now):
        if self.key != key or self.pos is None:
            self.key, self.pos, self.quat, self.vel, self.at = key, pos, quat, (0.0, 0.0, 0.0), now
            return pos, quat
        dt = max(0.0, min(0.1, now - self.at))
        self.at = now
        hl = max(1e-3, self.half_life)
        omega = 2.0 * math.log(2) / hl          # critically damped spring for this half-life
        x = omega * dt
        decay = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x)
        new_pos, new_vel = [], []
        for p, v, t in zip(self.pos, self.vel, pos):
            change = p - t
            temp = (v + omega * change) * dt
            new_vel.append((v - omega * temp) * decay)
            new_pos.append(t + (change + temp) * decay)
        self.pos, self.vel = tuple(new_pos), tuple(new_vel)
        self.quat = q_slerp(self.quat, quat, 1.0 - 0.5 ** (dt / hl))
        return self.pos, self.quat


# ---------------------------------------------------------------------------
# The rig
# ---------------------------------------------------------------------------

STICK_HOLD_SECONDS = 0.35       # a held stick counts while messages keep coming


class Rig:
    """Owns every bit of camera state between phone messages. Not thread
    safe: the server's send loop is its only caller."""

    def __init__(self, views_path: Path | None = None):
        self.views = CarViews(views_path)
        self.free = False
        self.restart = 0
        self.last_ev = None
        self.walker = Walker()
        self.gait = Gait()
        self.motion = CarMotion()
        self.handheld = Handheld()
        self.stabilizer = Stabilizer()
        self.gap_zoom = GapZoom()
        self.gap_info = None
        self.saved_ok = None               # result of the last SAVE (None = none yet)

    # -- commands --
    def command(self, name):
        if name == "recenter":
            self.restart += 1
            self.views.revert()
        elif name == "save" and not self.free:
            self.saved_ok = self.views.save()

    def _follow(self, msg):
        """Mode, view and the one-shot command from a message."""
        if msg["free"] != self.free:
            self.free = msg["free"]
            self.restart += 1
            self.walker.reset()
            self.views.revert()
        self.views.select(msg["view"])
        ev = msg["ev"]
        if ev is not None and ev[0] != self.last_ev:
            first = self.last_ev is None
            self.last_ev = ev[0]
            if not first:                 # a reconnecting phone doesn't replay its last command
                self.command(ev[1])

    def pause(self):
        """No phone: the game has its camera back. Start fresh next time."""
        self.views.pause()
        self.walker.reset()
        self.gait.reset()
        self.motion.reset()
        self.stabilizer.reset()
        self.gap_zoom.reset()
        self.gap_info = None

    # -- one step --
    def step(self, msg, now, fresh=True, vehicle=None, speed=None, accel=None):
        """One camera shot from the latest phone message. `fresh`: messages
        are still arriving (a held stick counts). `vehicle`: {"dims",
        "seat_across"} for the car the player is in. `speed` m/s and
        `accel` (felt, m/s^2 along the car's right/up/forward) drive the effects."""
        self._follow(msg)
        o = msg["opts"]
        vehicle = vehicle or {}
        dims = vehicle.get("dims") if _dims_ok(vehicle.get("dims")) else DEFAULT_DIMS
        across = vehicle.get("seat_across") or DEFAULT_SEAT_ACROSS
        stick = msg["stick"] if fresh else (0.0, 0.0, 0.0)
        look = phone_look(msg["look"], o["level"])
        head = msg["pos"]
        head = (head[0], head[1], -head[2]) if head else (0.0, 0.0, 0.0)    # +z forward
        fov = lens_fov(msg["zoom"], msg["lens"])
        move = (0.0, 0.0, 0.0)
        effects = not (o["steady"] or (self.free and o["drone"]))

        if self.free:
            move = self.walker.step(stick, now, run=o["run"], drone=o["drone"])
            pos = head
            if o["walk"] and effects:
                pos, look = add_offset(pos, look, self.gait.step(move, now))
            else:
                self.gait.reset()
            self.motion.reset()
            self.gap_zoom.reset()
            self.gap_info = None
        else:
            self.views.nudge(stick, look, now)
            pos = tuple(m + h for m, h in zip(self.views.position(dims, across), head))
            if msg["pos"] is None:
                pos = tuple(p + d for p, d in zip(pos, neck_swing(look)))
            if o["motion"] and effects:
                pos, look = add_offset(pos, look, self.motion.step(accel, speed, now))
            else:
                self.motion.reset()
            fov, pos = self._gap(msg, fov, pos, look, now, speed, dims)
            self.gait.reset()

        space = "world" if self.free else "car"
        self.stabilizer.half_life = SMOOTHING[o["smooth"]]
        pos, look = self.stabilizer.step((space, self.restart), pos, look, now)
        self.handheld.level = o["handheld"]
        pos, look = add_offset(pos, look, self.handheld.step(now))
        return Shot(space=space, pos=pos, quat=look, fov=max(10.0, min(120.0, fov)),
                    move=move, restart=self.restart, level=o["level"], drone=o["drone"],
                    fly=o["fly"], steady=o["steady"])

    def _gap(self, msg, fov, pos, look, now, speed, dims):
        gap = msg["gap"]
        if gap is None or self.views.view != "gap":
            self.gap_zoom.reset()
            self.gap_info = None
            return fov, pos
        mph = (speed or 0.0) * MPS_TO_MPH
        zoom = self.gap_zoom.update(msg["zoom"] * gap_speed_curve(mph, gap["start"], gap["out"]), now)
        fov, pull = gap_lens(zoom, msg["lens"], dims[2])
        self.gap_info = {"zoom": round(zoom, 2), "mph": round(mph) if speed is not None else None}
        return fov, pull_back(pos, look, pull)

    def info(self):
        return {"mode": "free" if self.free else "car", "view": self.views.view,
                "offset": [round(v, 3) for v in self.views.offset], "gap": self.gap_info}
