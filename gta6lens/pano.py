# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""360 degree pictures from six views, and the 360 tags of an MP4.

The camera looks six ways from one place (ahead, left, behind, right, up,
down), each view a little wider than its 90 degrees. `Stitcher` lays them on
one 2:1 picture (equirectangular: what a 360 camera like an Insta360 gives
after export, and what YouTube, VLC and phones play as 360). Where two views
overlap they are blended, after their brightness is matched: the game sets
its exposure for each view on its own.

`tag_360` writes the two standard marks into the file: Google's spherical
video XML (v1, a `uuid` box) and the `st3d` / `sv3d` boxes (v2).
"""
from __future__ import annotations

import math
import os
import struct
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

from . import geom

FACE_FOV = 96.0                  # degrees: 3 more on each side than the cube needs
# (yaw to the left, pitch up) of each view
FACES = {"front": (0, 0), "left": (90, 0), "back": (180, 0), "right": (-90, 0), "up": (0, 90), "down": (0, -90)}
SIZES = {"4K": 3840, "5.7K": 5760, "8K": 7680}
SLACK = 0.2                      # views that agree this well (log) keep their own brightness


def face_quats(quat=None):
    """The six views' orientations around a camera's (level when None)."""
    base = quat or (0.0, 0.0, 0.0, 1.0)
    return [geom.q_norm(geom.q_mul(base, geom.q_from_angles(math.radians(p), 0.0, math.radians(y))))
            for y, p in FACES.values()]


def side_of(axes, d):
    """Which edge of a view points that way: 0 right, 1 left, 2 top, 3 bottom."""
    r, _, u = axes
    across, up = float(np.dot(r, d)), float(np.dot(u, d))
    return (0 if across > 0 else 1) if abs(across) > abs(up) else (2 if up > 0 else 3)


class Stitcher:
    """Six square pictures (n x n x 3, uint8) to one of width x width / 2."""
    BANDS = 16

    def __init__(self, width: int, face: int, fov: float = FACE_FOV):
        self.width, self.height, self.face = width, width // 2, face
        self._pool = ThreadPoolExecutor(max(2, min(12, (os.cpu_count() or 4) - 2)), "pano")
        reach = math.tan(math.radians(fov) / 2)
        half = face / 2.0
        axes = [geom.q_cols(q) for q in face_quats()]
        lon = (np.arange(width, dtype=np.float32) + 0.5) / width * 2 * np.pi - np.pi    # the middle is ahead
        lat = np.pi / 2 - (np.arange(self.height, dtype=np.float32) + 0.5) / self.height * np.pi
        edges = np.linspace(0, self.height, self.BANDS + 1).astype(int)
        self._bands = [(a, b) for a, b in zip(edges, edges[1:]) if b > a]
        margin = reach - 1.0

        def prepare(band):
            a, b = band
            la, lo = np.meshgrid(lat[a:b], lon, indexing="ij")
            d = np.stack([np.sin(lo) * np.cos(la), np.cos(lo) * np.cos(la), np.sin(la)], -1).astype(np.float32)
            out, total = [], np.zeros(la.shape, np.float32)
            for i, (r, f, u) in enumerate(axes):
                z = d @ np.array(f, np.float32)
                with np.errstate(divide="ignore", invalid="ignore"):
                    x, y = d @ np.array(r, np.float32) / z, d @ np.array(u, np.float32) / z
                edge = np.maximum(np.abs(x), np.abs(y))
                w = np.where((z > 0) & (edge < reach), np.clip((reach - edge) / (2 * margin), 0, 1), 0).astype(np.float32)
                where = np.flatnonzero(w)
                if not len(where):
                    continue
                w = w.ravel()[where]
                total.ravel()[where] += w
                px = np.clip((x.ravel()[where] / reach + 1) * half - 0.5, 0, face - 1.001)
                py = np.clip((1 - y.ravel()[where] / reach) * half - 0.5, 0, face - 1.001)
                ix, iy = px.astype(np.int32), py.astype(np.int32)
                out.append([i, where.astype(np.int32), iy * face + ix, (px - ix)[:, None], (py - iy)[:, None], w])
            flat = total.ravel()
            for row in out:
                row[5] = (row[5] / flat[row[1]])[:, None]
            return out
        self._maps = list(self._pool.map(prepare, self._bands))
        self._gains = np.ones((6, 3), np.float32)
        self._edges = np.zeros((6, 4), np.float32)    # log: right, left, top, bottom of each view
        self._seams = self._find_seams(axes, reach)

    def _find_seams(self, axes, reach, n=48):
        """Pixels of two views that show the same direction, along each of the cube's edges."""
        out = []
        t = np.linspace(-0.92, 0.92, n)
        for i in range(6):
            for j in range(i + 1, 6):
                fi, fj = np.array(axes[i][1]), np.array(axes[j][1])
                if abs(fi @ fj) > 0.5:
                    continue                    # opposite: no edge
                along = np.cross(fi, fj)
                d = fi + fj + np.outer(t, along)
                spots = []
                for k in (i, j):
                    r, f, u = (np.array(v) for v in axes[k])
                    x, y = d @ r / (d @ f) / reach, d @ u / (d @ f) / reach
                    px = np.clip((x + 1) * self.face / 2, 0, self.face - 1).astype(int)
                    py = np.clip((1 - y) * self.face / 2, 0, self.face - 1).astype(int)
                    spots.append((py, px))
                sides = [side_of(axes[i], fj), side_of(axes[j], fi)]
                out.append((i, j, *spots, *sides))
        return out

    def match(self, faces, settle=0.25):
        """How much brighter or darker each view has to be to agree with its
        neighbours (least squares over the edges), and what is left at each
        edge: the game darkens the top of the screen, so the darker of two
        edges is lifted to the other, fading out towards the view's middle.
        Eased over time."""
        rows, right, found = [], [], []
        for i, j, (yi, xi), (yj, xj), ei, ej in self._seams:
            a, b = faces[i][yi, xi].astype(np.float32), faces[j][yj, xj].astype(np.float32)
            ok = ((a > 12) & (a < 243) & (b > 12) & (b < 243)).all(1)
            if ok.sum() < 8:
                continue
            row = np.zeros(6, np.float32)
            row[i], row[j] = 1, -1
            rows.append(row)
            right.append(np.full(3, np.median(np.log(b[ok]) - np.log(a[ok]))))    # one for all colours: whites stay white
            found.append((i, j, ei, ej))
        want, edges = np.zeros((6, 3), np.float32), np.zeros((6, 4), np.float32)
        if rows:
            a = np.vstack(rows + [np.eye(6, dtype=np.float32) * 0.15])
            b = np.vstack(right + [np.zeros((6, 3), np.float32)])
            want = np.linalg.lstsq(a, b, rcond=None)[0]
            want = np.clip(want - want.mean(0), -0.6, 0.6)
            t = np.clip(np.abs(want) / SLACK - 0.5, 0, 1)
            want = want * t * t * (3 - 2 * t)               # nearly equal views stay as they are
            for (i, j, ei, ej), off in zip(found, right):
                rest = float(np.clip((off - want[i] + want[j]).mean(), -0.4, 0.4))
                if rest > 0:
                    edges[i, ei] = rest
                else:
                    edges[j, ej] = -rest
        if settle >= 1 or not hasattr(self, "_log_gains"):
            self._log_gains, self._edges = want, edges
        else:
            self._log_gains = self._log_gains + (want - self._log_gains) * settle
            self._edges = self._edges + (edges - self._edges) * settle
        self._gains = np.exp(self._log_gains).astype(np.float32)

    def _lift(self, i):
        """What each pixel of view i is multiplied with for its edges (flat), or None."""
        e = self._edges[i]
        if not e.any():
            return None
        t = (np.arange(self.face, dtype=np.float32) + 0.5) / self.face * 2 - 1
        up, down = np.clip(t, 0, 1) ** 3, np.clip(-t, 0, 1) ** 3
        return np.exp(np.add.outer(e[2] * down + e[3] * up, e[0] * up + e[1] * down)).astype(np.float32).ravel()

    def stitch(self, faces, match=True):
        faces = [np.ascontiguousarray(f[:, :, :3]) for f in faces]
        if match:
            self.match(faces)
        flat = [f.reshape(-1, 3) for f in faces]
        lift = [self._lift(i) if match else None for i in range(6)]
        out = np.empty((self.height, self.width, 3), np.uint8)
        n = self.face

        def band(k):
            a, b = self._bands[k]
            acc = np.zeros(((b - a) * self.width, 3), np.float32)
            for i, where, at, fx, fy, w in self._maps[k]:
                src = flat[i]
                top = src[at] * (1 - fx) + src[at + 1] * fx
                low = src[at + n] * (1 - fx) + src[at + n + 1] * fx
                if lift[i] is not None:
                    w = w * lift[i][at][:, None]
                acc[where] += (top * (1 - fy) + low * fy) * w * self._gains[i]
            out[a:b] = np.clip(acc + 0.5, 0, 255).reshape(b - a, self.width, 3)
        list(self._pool.map(band, range(len(self._bands))))
        return out

    def close(self):
        self._pool.shutdown(wait=True, cancel_futures=True)


# ------------------------------------------------------------------ the MP4
SPHERICAL_UUID = bytes.fromhex("ffcc8263f8554a938814587a02521fdd")
XML = ('<?xml version="1.0"?><rdf:SphericalVideo xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" '
       'xmlns:GSpherical="http://ns.google.com/videos/1.0/spherical/">'
       "<GSpherical:Spherical>true</GSpherical:Spherical><GSpherical:Stitched>true</GSpherical:Stitched>"
       "<GSpherical:StitchingSoftware>GTA6Lens</GSpherical:StitchingSoftware>"
       "<GSpherical:ProjectionType>equirectangular</GSpherical:ProjectionType></rdf:SphericalVideo>")
SAMPLE_ENTRIES = (b"avc1", b"avc3", b"hvc1", b"hev1", b"av01")
CONTAINERS = (b"moov", b"trak", b"mdia", b"minf", b"stbl")


def _box(kind: bytes, body: bytes) -> bytes:
    return struct.pack(">I", 8 + len(body)) + kind + body


def _boxes(data, a, b):
    """(kind, start, body start, end) of the boxes in data[a:b]."""
    while a + 8 <= b:
        size, kind = struct.unpack_from(">I4s", data, a)
        body = a + 8
        if size == 1:
            size, body = struct.unpack_from(">Q", data, a + 8)[0], a + 16
        elif size == 0:
            size = b - a
        if size < body - a or a + size > b:
            raise ValueError("the video file is damaged")
        yield kind, a, body, a + size
        a += size


def _is_video(trak: bytes) -> bool:
    return b"vide" in trak[:4096] or any(e in trak for e in SAMPLE_ENTRIES)


def _with_tags(moov: bytes) -> bytes:
    """moov's body with the 360 marks in its video track."""
    out = b""
    for kind, a, body, end in _boxes(moov, 0, len(moov)):
        part = moov[a:end]
        if kind == b"trak" and _is_video(part):
            part = _box(b"trak", _tag_track(moov[body:end]) + _box(b"uuid", SPHERICAL_UUID + XML.encode()))
        out += part
    return out


def _tag_track(data: bytes) -> bytes:
    out = b""
    for kind, a, body, end in _boxes(data, 0, len(data)):
        if kind in CONTAINERS:
            out += _box(kind, _tag_track(data[body:end]))
        elif kind == b"stsd":
            head, entries = data[body:body + 8], b""
            for k, x, b, e in _boxes(data, body + 8, end):
                entry = data[x:e]
                if k in SAMPLE_ENTRIES:
                    proj = _box(b"proj", _box(b"prhd", struct.pack(">Iiii", 0, 0, 0, 0))
                                + _box(b"equi", struct.pack(">IIIII", 0, 0, 0, 0, 0)))
                    entry = _box(k, data[b:e] + _box(b"st3d", b"\0\0\0\0\0")
                                 + _box(b"sv3d", _box(b"svhd", b"\0\0\0\0GTA6Lens\0") + proj))
                entries += entry
            out += _box(b"stsd", head + entries)
        elif kind == b"uuid" and data[body:body + 16] == SPHERICAL_UUID:
            continue
        else:
            out += data[a:end]
    return out


def _shift(data: bytes, by: int, after: int) -> bytes:
    """The chunk offsets in moov's body moved by `by` (what comes after `after` in the file)."""
    data = bytearray(data)

    def walk(a, b):
        for kind, _, body, end in list(_boxes(data, a, b)):
            if kind in CONTAINERS:
                walk(body, end)
            elif kind in (b"stco", b"co64"):
                n = struct.unpack_from(">I", data, body + 4)[0]
                fmt, size = (">I", 4) if kind == b"stco" else (">Q", 8)
                for i in range(n):
                    at = body + 8 + i * size
                    v = struct.unpack_from(fmt, data, at)[0]
                    if v >= after:
                        struct.pack_into(fmt, data, at, v + by)
    walk(0, len(data))
    return bytes(data)


def tag_360(path) -> None:
    """Marks an MP4 (H.264, HEVC or AV1) as a 360 video, in place."""
    path = Path(path)
    size = path.stat().st_size
    moov = None
    with open(path, "rb") as f:
        at = 0
        while at + 8 <= size:
            f.seek(at)
            head = f.read(16)
            n, kind = struct.unpack_from(">I4s", head)
            if n == 1:
                n = struct.unpack_from(">Q", head, 8)[0]
            elif n == 0:
                n = size - at
            if n < 8:
                raise ValueError("the video file is damaged")
            if kind == b"moov":
                f.seek(at + 8)
                moov = at, n, f.read(n - 8)
                break
            at += n
    if moov is None:
        raise ValueError("this isn't a finished MP4 file")
    at, n, body = moov
    new = _with_tags(body)
    if b"sv3d" not in new:
        raise ValueError("there is no video in this file")
    grown = len(new) - len(body)
    new = _box(b"moov", _shift(new, grown, at + n))
    tmp = path.with_name(path.name + ".tmp")
    with open(path, "rb") as f, open(tmp, "wb") as g:
        left = at
        while left:
            chunk = f.read(min(1 << 22, left))
            g.write(chunk)
            left -= len(chunk)
        g.write(new)
        f.seek(at + n)
        while chunk := f.read(1 << 22):
            g.write(chunk)
    os.replace(tmp, path)
