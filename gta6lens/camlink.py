# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""GTA6Lens <-> its camera mod (gta6lens_cam.dll, mod/src/lib.rs) inside the game.

The mod commits one block of memory at a fixed address in the game's process
(the first free of ADDRESSES) with a header (MAGIC, VERSION). GTA6Lens finds
it there and talks to the mod with plain reads and writes of that block:

  * GTA6Lens writes, about 90 times a second, the camera pose onto a short
    timeline (RING samples under a seqlock); the mod shows the camera a few
    hundredths of a second in the past, between the poses around that moment,
    once per game frame.
  * The mod copies the game's side into the block every frame: the gameplay
    camera, the player, the vehicle they're in, and where they sit in it.

CameraLink speaks the small interface the rest of GTA6Lens uses
(send_pose / status / restore_camera / close) and turns the phone's poses into
what the mod needs:

  * Car View (mode 0): metres from the driver's eye along the vehicle's right /
    up / forward axes plus a look rotation in the vehicle's frame. The mod
    attaches the camera to the vehicle, so the game places it from the vehicle
    every frame and it never lags behind. With `level` the look keeps the
    horizon level instead of tilting with the vehicle.
  * Freecam (mode 1): a camera walking in the world, started at the driver's
    eye (or at the game's camera on foot), moved by the stick, with an optional
    drone inertia and a ground limit near the vehicle.

Axes: everything above this module (rig, server) uses
GTA6Lens's frame: x right, y up, z forward. GTA VI's world and vehicles use x
east/right, y north/forward, z up. Swapping y and z turns one into the other
(it also flips the handedness, which is what the two frames differ by), so the
conversion is `_g()` both ways.
"""
from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import math
import threading
import time

from . import config

MAGIC = int.from_bytes(b"G6LCAM01", "little")
VERSION = 3                      # 2: the camera on screen (VIEW_AT), 3: the scene (SCENE_AT)
ADDRESSES = (0x0000_4736_4C00_0000, 0x0000_4736_4D00_0000, 0x0000_4736_4E00_0000, 0x0000_4736_4F00_0000)
RING = 16

SPACE_WORLD, SPACE_CAR, SPACE_CAR_LEVEL = 0, 1, 2
ST_IDLE, ST_SHOWING, ST_WAITING = 0, 1, 2
REASONS = {0: "showing", 1: "no poses", 2: "poses too old", 3: "not in story mode (menu or loading)",
           4: "a cutscene is playing", 5: "not in a vehicle", 6: "the game has no free camera",
           7: "a mission camera is on screen"}
F_FOCUS = 1

# The driver's eye above the player's own position when seated (metres, up).
EYE_ABOVE_PED = 0.62
EYE_FORWARD = 0.08
DEFAULT_EYE = (-0.38, 0.55, 0.0)      # GTA6Lens frame, from the vehicle's origin

# The phone's Field of View calls 70 degrees "1x" by default; GTA VI's
# gameplay camera shows about 50 degrees (vertical). Lens-correct mapping:
# tan(fov / 2) is scaled, so every zoom step keeps its magnification.
FOV_ONE_X_PHONE = 70.0
FOV_ONE_X_GAME = 50.0
FOV_LIMITS = (5.0, 110.0)


def game_fov(phone_fov: float) -> float:
    k = math.tan(math.radians(FOV_ONE_X_GAME) / 2) / math.tan(math.radians(FOV_ONE_X_PHONE) / 2)
    f = 2 * math.degrees(math.atan(math.tan(math.radians(max(1.0, min(170.0, phone_fov))) / 2) * k))
    return max(FOV_LIMITS[0], min(FOV_LIMITS[1], f))


class Sample(ctypes.Structure):
    _fields_ = [("t", ctypes.c_double), ("pos", ctypes.c_double * 3), ("q", ctypes.c_float * 4)]


class Block(ctypes.Structure):
    _fields_ = [
        ("magic", ctypes.c_uint64), ("version", ctypes.c_uint32), ("size", ctypes.c_uint32),
        ("generation", ctypes.c_uint32), ("_pad0", ctypes.c_uint32),
        ("heartbeat", ctypes.c_double), ("ticks", ctypes.c_uint32), ("applied", ctypes.c_uint32),
        ("state", ctypes.c_uint32), ("reason", ctypes.c_uint32),
        ("game_seq", ctypes.c_uint32), ("in_vehicle", ctypes.c_uint32), ("game_t", ctypes.c_double),
        ("cam_pos", ctypes.c_double * 3), ("cam_rot", ctypes.c_float * 3), ("cam_fov", ctypes.c_float),
        ("ped_pos", ctypes.c_double * 3), ("veh_pos", ctypes.c_double * 3),
        ("veh_axes", ctypes.c_float * 9), ("veh_vel", ctypes.c_float * 3),
        ("veh_addr", ctypes.c_uint64), ("ped_local", ctypes.c_float * 3), ("cutscene", ctypes.c_uint32),
        ("seq", ctypes.c_uint32), ("active", ctypes.c_uint32), ("space", ctypes.c_uint32),
        ("head", ctypes.c_uint32), ("delay", ctypes.c_double), ("fov", ctypes.c_float),
        ("flags", ctypes.c_uint32),
        ("ring", Sample * RING),
    ]


assert ctypes.sizeof(Sample) == 48 and Block.seq.offset == 224 and Block.ring.offset == 256
assert ctypes.sizeof(Block) == 256 + 48 * RING
APP_OFFSET = Block.active.offset            # what GTA6Lens writes: active .. ring
APP_SIZE = ctypes.sizeof(Block) - APP_OFFSET
GAME_SIZE = Block.seq.offset                # what the mod writes

# ---- the camera on screen (mod version 2: `View` at VIEW_AT), for Synthesizer keys
VIEW_AT = 1024


class View(ctypes.Structure):
    _fields_ = [("seq", ctypes.c_uint32), ("_pad", ctypes.c_uint32), ("t", ctypes.c_double),
                ("pos", ctypes.c_double * 3), ("rot", ctypes.c_float * 3), ("fov", ctypes.c_float)]


assert ctypes.sizeof(View) == 56

# ---- the scene (mod version 3, mod/src/scene.rs): what the Synthesizer puts into the world
SCENE_AT, SCENE_STATE_AT, SCENE_MAX = 4096, 16384, 64
KINDS = {"prop": 1, "ped": 2, "vehicle": 3}
W_VISIBLE, W_MOVING, W_LOOP, W_UPPER = 1, 2, 4, 8
H_FREEZE_CLOCK, H_HIDE_HUD, H_EVEN = 1, 2, 4
LOADING, ALIVE, FAILED = 1, 2, 3
ACTOR_ERRORS = {1: "the game doesn't have it", 2: "it didn't load in time", 3: "the game refused it here"}


class Head(ctypes.Structure):
    _fields_ = [("seq", ctypes.c_uint32), ("count", ctypes.c_uint32), ("beat", ctypes.c_double),
                ("at", ctypes.c_double), ("time_scale", ctypes.c_float), ("clock", ctypes.c_int32),
                ("weather", ctypes.c_uint32), ("flags", ctypes.c_uint32), ("cam_target", ctypes.c_uint32),
                ("traffic", ctypes.c_float)]


class Want(ctypes.Structure):
    _fields_ = [("id", ctypes.c_uint32), ("kind", ctypes.c_uint32), ("model", ctypes.c_uint64),
                ("config", ctypes.c_uint32), ("config2", ctypes.c_uint32), ("flags", ctypes.c_uint32),
                ("jump", ctypes.c_uint32), ("pos", ctypes.c_float * 3), ("heading", ctypes.c_float),
                ("vel", ctypes.c_float * 3), ("anim_dict", ctypes.c_uint32), ("anim_clip", ctypes.c_uint32),
                ("anim_serial", ctypes.c_uint32), ("anim_rate", ctypes.c_float), ("retry", ctypes.c_uint32)]


class SceneState(ctypes.Structure):
    _fields_ = [("seq", ctypes.c_uint32), ("count", ctypes.c_uint32), ("t", ctypes.c_double),
                ("veh_model", ctypes.c_uint64), ("veh_config", ctypes.c_uint32), ("veh_config2", ctypes.c_uint32),
                ("ped_model", ctypes.c_uint64), ("time_scale", ctypes.c_float), ("clock", ctypes.c_uint32),
                ("aim_pos", ctypes.c_float * 3), ("aim_hit", ctypes.c_uint32), ("veh_box", ctypes.c_float * 6)]


class Is(ctypes.Structure):
    _fields_ = [("id", ctypes.c_uint32), ("state", ctypes.c_uint32), ("error", ctypes.c_uint32),
                ("drawn", ctypes.c_uint32), ("pos", ctypes.c_float * 3), ("heading", ctypes.c_float),
                ("axes", ctypes.c_float * 9), ("vel", ctypes.c_float * 3), ("bounds", ctypes.c_float * 6)]


ASK_AT, ASK_MAX = 32768, 2048


class Ask(ctypes.Structure):
    _fields_ = [("asked", ctypes.c_uint32), ("answered", ctypes.c_uint32), ("count", ctypes.c_uint32),
                ("_pad", ctypes.c_uint32), ("yes", ctypes.c_uint32 * (ASK_MAX // 32)),
                ("models", ctypes.c_uint64 * ASK_MAX)]


class SceneOut(ctypes.Structure):
    _fields_ = [("head", Head), ("rows", Want * SCENE_MAX)]


class SceneIn(ctypes.Structure):
    _fields_ = [("head", SceneState), ("rows", Is * SCENE_MAX)]


assert (ctypes.sizeof(Head), ctypes.sizeof(Want)) == (48, 80)
assert (ctypes.sizeof(SceneState), ctypes.sizeof(Is)) == (88, 104)
assert Want.pos.offset == 32 and Want.retry.offset == 76 and Is.axes.offset == 32 and SceneState.aim_pos.offset == 48


_k32 = ctypes.WinDLL("kernel32", use_last_error=True)
_k32.OpenProcess.restype = wt.HANDLE
_k32.OpenProcess.argtypes = [wt.DWORD, wt.BOOL, wt.DWORD]
_k32.ReadProcessMemory.argtypes = [wt.HANDLE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t,
                                   ctypes.POINTER(ctypes.c_size_t)]
_k32.WriteProcessMemory.argtypes = [wt.HANDLE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t,
                                    ctypes.POINTER(ctypes.c_size_t)]
_k32.CloseHandle.argtypes = [wt.HANDLE]


class MEMORY_BASIC_INFORMATION(ctypes.Structure):
    _fields_ = [("BaseAddress", ctypes.c_void_p), ("AllocationBase", ctypes.c_void_p),
                ("AllocationProtect", wt.DWORD), ("PartitionId", wt.WORD),
                ("RegionSize", ctypes.c_size_t), ("State", wt.DWORD), ("Protect", wt.DWORD),
                ("Type", wt.DWORD)]


_k32.VirtualQueryEx.argtypes = [wt.HANDLE, ctypes.c_void_p, ctypes.POINTER(MEMORY_BASIC_INFORMATION),
                                ctypes.c_size_t]
_k32.VirtualQueryEx.restype = ctypes.c_size_t

PROCESS_ACCESS = 0x0008 | 0x0010 | 0x0020 | 0x0400     # VM_OPERATION | VM_READ | VM_WRITE | QUERY


class _Proc:
    def __init__(self, pid: int):
        self.pid = pid
        self.h = _k32.OpenProcess(PROCESS_ACCESS, False, pid)
        if not self.h:
            raise OSError(f"can't open the game's process (err {ctypes.get_last_error()})")

    def read_into(self, at: int, obj, size: int | None = None) -> bool:
        size = ctypes.sizeof(obj) if size is None else size
        got = ctypes.c_size_t()
        return bool(_k32.ReadProcessMemory(self.h, ctypes.c_void_p(at), ctypes.byref(obj), size,
                                           ctypes.byref(got))) and got.value == size

    def write_from(self, at: int, buf, size: int) -> bool:
        put = ctypes.c_size_t()
        return bool(_k32.WriteProcessMemory(self.h, ctypes.c_void_p(at), buf, size,
                                            ctypes.byref(put))) and put.value == size

    def region(self, at: int):
        m = MEMORY_BASIC_INFORMATION()
        if not _k32.VirtualQueryEx(self.h, ctypes.c_void_p(at), ctypes.byref(m), ctypes.sizeof(m)):
            return None
        return m

    def close(self):
        if self.h:
            _k32.CloseHandle(self.h)
            self.h = None


def find_block(proc: _Proc) -> int | None:
    """The mod's block in the game, or None (the mod isn't there or hasn't started)."""
    for addr in ADDRESSES:
        m = proc.region(addr)
        if m is None or m.State != 0x1000 or (m.BaseAddress or 0) != addr or m.Protect not in (0x04, 0x40):
            continue
        head = Block()
        if proc.read_into(addr, head, 16) and head.magic == MAGIC and 1 <= head.version <= VERSION:
            return addr
    return None


def module_present(pid: int, max_age: float = 2.0) -> bool:
    """The camera mod is in this game and running (its heartbeat is fresh)."""
    try:
        proc = _Proc(pid)
    except OSError:
        return False
    try:
        at = find_block(proc)
        if at is None:
            return False
        b = Block()
        return proc.read_into(at, b, GAME_SIZE) and time.perf_counter() - b.heartbeat <= max_age
    finally:
        proc.close()


# ---------------------------------------------------------------- maths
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


def q_axes(q):
    """The matrix columns of a rotation (in GTA6Lens's frame: right, up, forward)."""
    x, y, z, w = q
    return ((1 - 2 * (y * y + z * z), 2 * (x * y + w * z), 2 * (x * z - w * y)),
            (2 * (x * y - w * z), 1 - 2 * (x * x + z * z), 2 * (y * z + w * x)),
            (2 * (x * z + w * y), 2 * (y * z - w * x), 1 - 2 * (x * x + y * y)))


def axes_quat(c0, c1, c2):
    """The rotation whose matrix columns are c0, c1, c2."""
    m00, m01, m02 = c0[0], c1[0], c2[0]
    m10, m11, m12 = c0[1], c1[1], c2[1]
    m20, m21, m22 = c0[2], c1[2], c2[2]
    tr = m00 + m11 + m22
    if tr > 0:
        s = math.sqrt(tr + 1.0) * 2
        q = ((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s)
    elif m00 > m11 and m00 > m22:
        s = math.sqrt(1.0 + m00 - m11 - m22) * 2
        q = (0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s)
    elif m11 > m22:
        s = math.sqrt(1.0 + m11 - m00 - m22) * 2
        q = ((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s)
    else:
        s = math.sqrt(1.0 + m22 - m00 - m11) * 2
        q = ((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s)
    return q_norm(q)


def q_slerp(a, b, k):
    dot = sum(x * y for x, y in zip(a, b))
    if dot < 0.0:
        b, dot = tuple(-v for v in b), -dot
    if dot > 0.9995:
        return q_norm(tuple(x + (y - x) * k for x, y in zip(a, b)))
    ang = math.acos(max(-1.0, min(1.0, dot)))
    s = math.sin(ang)
    wa, wb = math.sin((1 - k) * ang) / s, math.sin(k * ang) / s
    return tuple(wa * x + wb * y for x, y in zip(a, b))


def _g(v):
    """GTA VI's axes <-> GTA6Lens's (swap y and z; its own inverse)."""
    return (v[0], v[2], v[1])


def to_game_quat(q):
    """A rotation in GTA6Lens's frame (columns right, up, forward) as GTA VI's
    quaternion (columns right, forward, up)."""
    r, u, f = q_axes(q)
    return axes_quat(_g(r), _g(f), _g(u))


def euler_axes(pitch, roll, yaw):
    """GTA VI's camera rotation (radians; yaw, then pitch, then roll) as the
    rows right, forward, up in GTA VI's world."""
    cy, sy = math.cos(yaw), math.sin(yaw)
    cp, sp = math.cos(pitch), math.sin(pitch)
    cr, sr = math.cos(roll), math.sin(roll)
    right0, fwd0, up0 = (cy, sy, 0.0), (-sy, cy, 0.0), (0.0, 0.0, 1.0)
    fwd1 = tuple(fwd0[i] * cp + up0[i] * sp for i in range(3))
    up1 = tuple(up0[i] * cp - fwd0[i] * sp for i in range(3))
    right2 = tuple(right0[i] * cr - up1[i] * sr for i in range(3))
    up2 = tuple(up1[i] * cr + right0[i] * sr for i in range(3))
    return right2, fwd1, up2


def level_frame(car):
    """(right, up, forward) of the vehicle's heading on level ground (GTA6Lens frame), or None."""
    r, _, f = car.axes
    n = math.hypot(f[0], f[2])
    if n < 0.2:
        return None
    fl = (f[0] / n, 0.0, f[2] / n)
    rl = (fl[2], 0.0, -fl[0])
    if rl[0] * r[0] + rl[2] * r[2] < 0:
        rl = (-rl[0], 0.0, -rl[2])
    return rl, (0.0, 1.0, 0.0), fl


def log(message):
    """%LOCALAPPDATA%/GTA6Lens/camera.log (shown in the self-test)."""
    try:
        path = config.data_dir() / "camera.log"
        if path.is_file() and path.stat().st_size > 500_000:
            path.replace(path.with_suffix(".old.log"))
        with open(path, "a", encoding="utf-8") as f:
            f.write(f"{time.strftime('%H:%M:%S')} {message}\n")
    except Exception:
        pass


def _combine(frame, v):
    r, u, f = frame
    return tuple(r[i] * v[0] + u[i] * v[1] + f[i] * v[2] for i in range(3))


class VehiclePose:
    """The player's vehicle in GTA6Lens's frame: pos and axes [right, up, forward]."""

    def __init__(self, pos, axes):
        self.pos = tuple(pos)
        self.axes = [tuple(a) for a in axes]

    def to_world(self, v):
        r, u, f = self.axes
        return tuple(v[0] * r[i] + v[1] * u[i] + v[2] * f[i] for i in range(3))

    def to_car(self, w):
        return tuple(sum(w[i] * a[i] for i in range(3)) for a in self.axes)

    def point_to_world(self, p):
        d = self.to_world(p)
        return tuple(self.pos[i] + d[i] for i in range(3))

    def point_to_car(self, w):
        return self.to_car(tuple(w[i] - self.pos[i] for i in range(3)))

    def to_dict(self):
        return {"pos": [round(v, 4) for v in self.pos],
                "axes": [[round(v, 6) for v in a] for a in self.axes]}


# ---------------------------------------------------------------- link
class CameraLink:
    """The camera mod in one game. Thread-safe: the pose loop, the status loop
    and Stop all use it."""

    SEND_INTERVAL = 1.0 / 90

    def __init__(self, pid: int, block: int | None = None, monitor: bool = True):
        self.pid = pid
        self._proc = _Proc(pid)
        self.block = block or find_block(self._proc)
        if self.block is None:
            self._proc.close()
            raise OSError("the camera mod isn't running in the game yet")
        self._lock = threading.RLock()
        self._closed = False
        self.lost = False
        self.game = Block()               # the mod's side, last read
        self._game_ok = 0.0
        self._app = Block()               # our side (only .active .. .ring are used)
        self._seq = 0
        self._scene_out = SceneOut()
        self._scene_seq = 0
        self._ask_lock = threading.Lock()
        self._space = None
        self._interval = self.SEND_INTERVAL
        self._last_send = None
        self._free = None
        self._steady = None
        self._sent = 0
        self._stats = (time.monotonic(), 0, 0, 0)
        self._telemetry = None
        self._tel_seq = 0
        self._vel = None
        self._car_pose = None
        self._ped_local = None
        self._stop = threading.Event()
        self._monitored = monitor
        self._read_game()
        self._generation = int(self.game.generation)
        self._thread = threading.Thread(target=self._monitor, daemon=True, name="g6l-camlink")
        if monitor:
            self._thread.start()

    # ---- the mod ----
    def hooked(self) -> bool:
        return self.module_alive()

    def module_alive(self, max_age=1.5) -> bool:
        return not self.lost and time.perf_counter() - self.game.heartbeat <= max_age

    def _read_game(self) -> bool:
        b = Block()
        for _ in range(3):
            if not self._proc.read_into(self.block, b, GAME_SIZE):
                return False
            if b.magic != MAGIC:
                self.lost = True
                return False
            if b.game_seq & 1:
                continue
            seq = ctypes.c_uint32()
            if self._proc.read_into(self.block + Block.game_seq.offset, seq) and seq.value == b.game_seq:
                break
        else:
            return False
        self.game = b
        self._game_ok = time.monotonic()
        return True

    # ---- the interface the rest of GTA6Lens uses ----
    def send_pose(self, shot) -> int:
        """Show one camera shot (shot.Shot). None hands the camera back to the game."""
        if self._closed:
            return 0
        if shot is None:
            self._deactivate()
            return 0
        now = time.perf_counter()
        with self._lock:
            if shot.space == "world":
                got = self._freecam(shot, now)
            else:
                self._free = None
                got = self._car_view(shot)
            if got is None:
                self._write(None, now)
                return 0
            space, pos, quat = got
            if shot.steady:
                pos, quat = self._steadycam(space, pos, quat, now)
            else:
                self._steady = None
            self._write((space, pos, quat, game_fov(shot.fov)), now)
        return 1

    def release(self) -> None:
        """Hand the camera (and its zoom) back to the game."""
        self.send_pose(None)

    def send_raw(self, space: str, pos, quat, fov: float, cut=False, ride=0) -> int:
        """Show a camera already in GTA VI's frame (the Synthesizer's): space
        "world" or "car" (metres along the vehicle's
        right / forward / up from its origin), quaternion columns right,
        forward, up, vertical field of view in the game's degrees. cut: a new
        view, not a move from the last one. ride: the scene's vehicle a "car"
        camera sits on (0: the player's)."""
        if self._closed:
            return 0
        sp = SPACE_CAR if space == "car" else SPACE_WORLD
        if sp == SPACE_CAR and not ride and not self.game.in_vehicle:
            with self._lock:
                self._write(None, time.perf_counter())
            return 0
        with self._lock:
            self._free = None
            self._steady = None
            self._write((sp, tuple(pos), q_norm(tuple(quat)), max(FOV_LIMITS[0], min(FOV_LIMITS[1], fov))),
                        time.perf_counter(), game=True, cut=cut)
        return 1

    # ---- the scene ----
    @property
    def scene_supported(self) -> bool:
        return int(self.game.version) >= 3

    def send_scene(self, wants, time_scale=-1.0, clock=-1, weather=0, freeze_clock=False, cam_target=0,
                   traffic=-1.0, hide_hud=False, even=False) -> bool:
        """What should be in the world now: `wants` are dicts of `Want`'s
        fields. Has to be sent again and again: three seconds after the last
        one the mod takes everything away. None ends it at once."""
        if self._closed or not self.scene_supported:
            return False
        with self._lock:
            o = self._scene_out
            now = time.perf_counter()
            if wants is None:
                o.head.count, o.head.beat = 0, 0.0
            else:
                h = o.head
                h.count, h.beat, h.at = min(SCENE_MAX, len(wants)), now, now
                h.time_scale, h.clock, h.weather = time_scale, clock, weather
                h.flags = (H_FREEZE_CLOCK if freeze_clock else 0) | (H_HIDE_HUD if hide_hud else 0) | (H_EVEN if even else 0)
                h.cam_target, h.traffic = cam_target, traffic
                for row, w in zip(o.rows, wants):
                    for k, v in w.items():
                        if k in ("pos", "vel"):
                            getattr(row, k)[:] = v
                        else:
                            setattr(row, k, v)
            size = ctypes.sizeof(Head) + o.head.count * ctypes.sizeof(Want)
            at = self.block + SCENE_AT
            self._scene_seq = (self._scene_seq + 1) | 1
            seq = ctypes.c_uint32(self._scene_seq)
            self._proc.write_from(at, ctypes.byref(seq), 4)
            self._proc.write_from(at + 4, ctypes.byref(o, 4), size - 4)
            self._scene_seq += 1
            seq.value = self._scene_seq
            return self._proc.write_from(at, ctypes.byref(seq), 4)

    def models_here(self, models, timeout=1.0):
        """Which of these models (hashes) the game has here: a set, or None
        when the mod doesn't answer. It knows a prop only near where the map
        uses it. Takes a moment: not for the UI thread."""
        if self._closed or not self.scene_supported:
            return None
        out = set()
        with self._ask_lock:
            for at in range(0, len(models), ASK_MAX):
                part = models[at:at + ASK_MAX]
                a = Ask()
                here = self.block + ASK_AT
                if not self._proc.read_into(here, a, 16):
                    return None
                number = (a.asked + 1) & 0xFFFFFFFF
                a.count = len(part)
                a.models[:len(part)] = part
                self._proc.write_from(here + 8, ctypes.byref(a, 8), Ask.models.offset - 8 + 8 * len(part))
                self._proc.write_from(here, ctypes.byref(ctypes.c_uint32(number)), 4)
                until = time.perf_counter() + timeout
                while True:
                    if not self._proc.read_into(here, a, Ask.models.offset):
                        return None
                    if a.answered == number:
                        break
                    if time.perf_counter() > until or self._closed:
                        return None
                    time.sleep(0.004)
                out.update(m for i, m in enumerate(part) if a.yes[i // 32] >> (i % 32) & 1)
        return out

    def read_scene(self):
        """What the mod says about the scene: (SceneState, {id: Is}), or None."""
        if self._closed or not self.scene_supported:
            return None
        s = SceneIn()
        for _ in range(4):
            if not self._proc.read_into(self.block + SCENE_STATE_AT, s):
                return None
            if s.head.seq & 1:
                time.sleep(0.0005)
                continue
            seq = ctypes.c_uint32()
            if self._proc.read_into(self.block + SCENE_STATE_AT, seq) and seq.value == s.head.seq:
                return s.head, {r.id: r for r in s.rows[:min(SCENE_MAX, s.head.count)]}
        return None

    # ---- the camera on screen ----
    @property
    def view_supported(self) -> bool:
        return int(self.game.version) >= 2

    def read_view(self):
        """The camera on screen as the mod last saw it: (pos, (pitch, roll, yaw), fov), or None."""
        if not self.view_supported:
            return None
        v = View()
        for _ in range(4):
            if not self._proc.read_into(self.block + VIEW_AT, v):
                return None
            if v.seq & 1:
                time.sleep(0.0005)
                continue
            seq = ctypes.c_uint32()
            if self._proc.read_into(self.block + VIEW_AT, seq) and seq.value == v.seq:
                return tuple(v.pos), tuple(v.rot), float(v.fov)
        return None

    def shown_camera(self):
        """The camera on screen, ours or the game's: (pos, quat, fov) in GTA
        VI's world frame (quaternion columns right, forward, up), or None.
        A mod from 0.1.0 only publishes the game's camera."""
        got = self.read_view()
        if got is not None:
            pos, rot, fov = got
        else:
            if time.monotonic() - self._game_ok > 0.5:
                return None
            g = self.game
            pos, rot, fov = tuple(g.cam_pos), tuple(g.cam_rot), float(g.cam_fov)
        r, f, u = euler_axes(rot[0], rot[1], rot[2])
        return tuple(pos), axes_quat(r, f, u), fov

    def vehicle_frame(self):
        """The player's vehicle in GTA VI's frame: (origin, (right, forward, up)), or None."""
        g = self.game
        if not g.in_vehicle or time.monotonic() - self._game_ok > 0.5:
            return None
        ax = list(g.veh_axes)
        return tuple(g.veh_pos), (tuple(ax[0:3]), tuple(ax[3:6]), tuple(ax[6:9]))

    def status(self, timeout: float = 0.0) -> dict | None:
        """What the rig and the phone need to know. None when the mod isn't answering.

        seat_across: the driver's eye to the passenger's eye (metres, + = to the
        right), once the player's seat is known; vehicle_dims: (width, height,
        length) when known; speed_mps / accel: the vehicle's speed and felt
        acceleration (m/s^2 along its right / up / forward axes)."""
        if self._closed or not self.module_alive():
            return None
        g = self.game
        in_vehicle = bool(g.in_vehicle) and self._car_pose is not None
        eye = self._eye()
        st = {
            "active_camera": "gta6lens" if g.state == ST_SHOWING else "game",
            "seat_across": -2.0 * eye[0] if in_vehicle and self._ped_local is not None else None,
            "vehicle_dims": None,
            "camera_frames": int(g.ticks),
            "camera_applied": int(g.applied),
            "in_vehicle": in_vehicle,
            "cutscene": bool(g.cutscene),
            "mod_state": int(g.state),
            "mod_reason": REASONS.get(int(g.reason), str(g.reason)),
        }
        tel = self._telemetry
        if tel and time.monotonic() - tel[0] < 0.5:
            st.update(speed_mps=tel[1], accel=tel[2])
        return st

    def car_pose(self, max_age=0.1):
        """The player's vehicle (VehiclePose, GTA6Lens frame), or None."""
        if time.monotonic() - self._game_ok > max(max_age, 0.05) or not self.game.in_vehicle:
            return None
        return self._car_pose

    def speed(self, max_age=0.1):
        tel = self._telemetry
        if tel and time.monotonic() - tel[0] <= max(max_age, 0.1):
            return tel[1]
        return None

    def restore_camera(self) -> None:
        return None

    def close(self):
        if self._closed:
            return
        if self._monitored:
            self._deactivate()
        self._closed = True
        self._stop.set()
        if self._thread.is_alive() and threading.current_thread() is not self._thread:
            self._thread.join(timeout=1.0)
        self._proc.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    # ---- poses ----
    def _eye(self):
        """The driver's eye from the vehicle's origin (GTA6Lens frame)."""
        pl = self._ped_local
        if pl is None:
            return DEFAULT_EYE
        return (pl[0], pl[2] + EYE_ABOVE_PED, pl[1] + EYE_FORWARD)

    def _car_view(self, shot):
        if self._car_pose is None or not self.game.in_vehicle:
            return None
        pos = tuple(e + v for e, v in zip(self._eye(), shot.pos))
        return (SPACE_CAR_LEVEL if shot.level else SPACE_CAR), pos, q_norm(shot.quat)

    def _game_camera(self):
        """The gameplay camera: (position, (right, up, forward)) in GTA6Lens's frame, or None."""
        g = self.game
        if time.monotonic() - self._game_ok > 0.5:
            return None
        r, f, u = euler_axes(g.cam_rot[0], g.cam_rot[1], g.cam_rot[2])
        return _g(tuple(g.cam_pos)), (_g(r), _g(u), _g(f))

    def _freecam(self, shot, now):
        """World camera: anchored at the driver's eye (or at the game's camera
        on foot) when Freecam starts or on recenter, then walked by the stick."""
        car = self._car_pose if self.game.in_vehicle else None
        f = self._free
        if f is None or f["restart"] != shot.restart:
            frame = level_frame(car) if car else None
            if car is not None and frame is not None:
                origin = car.point_to_world(self._eye())
            else:
                got = self._game_camera()
                if got is None:
                    return None
                origin, axes = got
                n = math.hypot(axes[2][0], axes[2][2]) or 1.0
                fl = (axes[2][0] / n, 0.0, axes[2][2] / n)
                rl = (fl[2], 0.0, -fl[0])
                if rl[0] * axes[0][0] + rl[2] * axes[0][2] < 0:
                    rl = (-rl[0], 0.0, -rl[2])
                frame = (rl, (0.0, 1.0, 0.0), fl)
            fr, _, ff = frame
            # +1 when right = (forward.z, 0, -forward.x) in this frame
            hand = 1.0 if fr[0] * ff[2] - fr[2] * ff[0] >= 0 else -1.0
            f = self._free = {"restart": shot.restart, "origin": origin, "frame": frame,
                              "hand": hand, "travel": [0.0, 0.0, 0.0], "vel": [0.0, 0.0, 0.0],
                              "t": now}
        dt = max(0.0, min(0.1, now - f["t"]))
        f["t"] = now
        frame_q = axes_quat(*f["frame"])
        quat = q_norm(q_mul(frame_q, shot.quat))
        _, _, fwd = q_axes(quat)
        n = math.hypot(fwd[0], fwd[2])
        fh = (fwd[0] / n, 0.0, fwd[2] / n) if n > 0.2 else f["frame"][2]
        rh = (f["hand"] * fh[2], 0.0, -f["hand"] * fh[0])
        mx, my, mz = shot.move
        target = [rh[i] * mx + (my if i == 1 else 0.0) + fh[i] * mz for i in range(3)]
        if shot.drone:                               # drone inertia
            k = 1.0 - math.exp(-dt / 0.9)
            f["vel"] = [v + (t - v) * k for v, t in zip(f["vel"], target)]
        else:
            f["vel"] = target
        f["travel"] = [p + v * dt for p, v in zip(f["travel"], f["vel"])]
        offset = _combine(f["frame"], shot.pos)
        pos = [f["origin"][i] + offset[i] + f["travel"][i] for i in range(3)]
        if not shot.fly and car is not None:          # keep above the ground near the vehicle
            if math.hypot(pos[0] - car.pos[0], pos[2] - car.pos[2]) < 30.0:
                floor = car.pos[1] - 0.45
                if pos[1] < floor:
                    f["travel"][1] += floor - pos[1]
                    f["vel"][1] = max(0.0, f["vel"][1])
                    pos[1] = floor
        return SPACE_WORLD, tuple(pos), quat

    def _steadycam(self, space, pos, quat, now):
        s = self._steady
        if s is None or s["space"] != space:
            self._steady = {"space": space, "pos": pos, "quat": quat, "t": now}
            return pos, quat
        dt = max(0.0, min(0.1, now - s["t"]))
        s["t"] = now
        kp = 1.0 - math.exp(-dt / 0.30)
        kq = 1.0 - math.exp(-dt / 0.22)
        s["pos"] = tuple(a + (b - a) * kp for a, b in zip(s["pos"], pos))
        s["quat"] = q_norm(q_slerp(s["quat"], quat, kq))
        return s["pos"], s["quat"]

    def _write(self, pose, now, game=False, cut=False):
        """Hand a pose (space, pos, quat, fov) to the mod, or None = the game's
        camera. game: already in GTA VI's frame (else GTA6Lens's). cut: the
        view before it stays until this moment, then this one is there."""
        a = self._app
        if pose is None:
            if a.active:
                a.active = 0
                self._commit()
            self._space = None
            return
        space, pos, quat, fov = pose
        if self._last_send is not None:
            gap = now - self._last_send
            if 0.0 < gap < 0.1:
                self._interval += (gap - self._interval) * 0.05
        self._last_send = now
        newest = a.ring[a.head % RING]
        snap = not a.active or self._space != space or now - newest.t > 0.25
        if cut and not snap:
            hold = (a.head + 1) % RING
            ctypes.memmove(ctypes.addressof(a.ring[hold]), ctypes.addressof(newest), ctypes.sizeof(Sample))
            a.ring[hold].t = now - 1e-5
            a.head = hold
        head = 0 if snap else (a.head + 1) % RING
        s1 = a.ring[head]
        s1.t = now
        gp, gq = (pos, quat) if game else (_g(pos), to_game_quat(quat))
        s1.pos[0], s1.pos[1], s1.pos[2] = gp
        s1.q[0], s1.q[1], s1.q[2], s1.q[3] = gq
        if snap:                                      # a fresh timeline: no blend from the old one
            for i in range(RING):
                if i != head:
                    ctypes.memmove(ctypes.addressof(a.ring[i]), ctypes.addressof(s1), ctypes.sizeof(Sample))
        a.head = head
        a.space = space
        a.fov = fov
        a.flags = F_FOCUS
        # shown about two pose intervals in the past: a late pose still
        # arrives before it is needed
        a.delay = max(0.02, min(0.06, self._interval * 2.0 + 0.008))
        a.active = 1
        self._commit()
        self._space = space
        self._sent += 1

    def _commit(self):
        """Our side of the block, under its seqlock (odd while writing)."""
        self._seq = (self._seq + 1) | 1
        seq = ctypes.c_uint32(self._seq)
        at = self.block + Block.seq.offset
        self._proc.write_from(at, ctypes.byref(seq), 4)
        self._proc.write_from(self.block + APP_OFFSET, ctypes.byref(self._app, APP_OFFSET), APP_SIZE)
        self._seq += 1
        seq.value = self._seq
        self._proc.write_from(at, ctypes.byref(seq), 4)

    def _deactivate(self):
        with self._lock:
            try:
                self._write(None, time.perf_counter())
            except Exception:
                pass
            self._free = None
            self._steady = None

    # ---- the game's side (monitor thread) ----
    def _monitor(self):
        tick = 0
        while not self._stop.wait(1.0 / 60):
            tick += 1
            try:
                if self._read_game():
                    self._watch_vehicle()
                if self.game.generation != self._generation and self.game.magic == MAGIC:
                    log("the camera mod restarted")
                    self._generation = int(self.game.generation)
                if tick % 60 == 0:
                    self._log_stats()
            except Exception:
                pass

    def _watch_vehicle(self):
        g = self.game
        now = time.monotonic()
        if not g.in_vehicle:
            self._car_pose = None
            self._ped_local = None
            self._telemetry = None
            self._vel = None
            return
        ax = list(g.veh_axes)
        right, fwd, up = ax[0:3], ax[3:6], ax[6:9]
        pose = VehiclePose(_g(tuple(g.veh_pos)), (_g(right), _g(up), _g(fwd)))
        self._car_pose = pose
        pl = tuple(g.ped_local)
        if all(math.isfinite(v) for v in pl) and abs(pl[0]) < 2.0 and abs(pl[1]) < 6.0 and abs(pl[2]) < 3.0:
            self._ped_local = pl
        world_v = _g(tuple(g.veh_vel))
        v = self._vel
        if v is not None and 0.004 < now - v[0] < 0.2:
            dt = now - v[0]
            k = 1.0 - math.exp(-dt / 0.05)
            sm = tuple(o + (n - o) * k for o, n in zip(v[1], world_v))
            acc_w = tuple((n - o) / dt for n, o in zip(sm, v[1]))
            acc_w = (acc_w[0], acc_w[1] + 9.80665, acc_w[2])   # felt: gravity included
            acc = pose.to_car(acc_w)
            old = self._telemetry[2] if self._telemetry else acc
            ka = 1.0 - math.exp(-dt / 0.08)
            acc = tuple(o + (n - o) * ka for o, n in zip(old, acc))
            self._tel_seq += 1
            self._telemetry = (now, math.sqrt(sum(c * c for c in world_v)), acc, self._tel_seq)
            self._vel = (now, sm)
        else:
            self._vel = (now, world_v)

    def _log_stats(self):
        """Every 10 s while GTA6Lens drives the camera: pose rate, mod ticks, frames shown."""
        now = time.monotonic()
        t0, sent0, ticks0, applied0 = self._stats
        if now - t0 < 10.0:
            return
        g = self.game
        dt = now - t0
        if self._sent != sent0:
            log(f"poses {(self._sent - sent0) / dt:.0f}/s, mod ticks {(g.ticks - ticks0) / dt:.0f}/s, "
                f"shown {(g.applied - applied0) / dt:.0f}/s, state {g.state} "
                f"({REASONS.get(int(g.reason), g.reason)}), space {self._space}")
        self._stats = (now, self._sent, int(g.ticks), int(g.applied))
