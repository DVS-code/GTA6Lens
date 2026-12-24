# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Small maths in GTA VI's own frame, for the Synthesizer.

GTA VI's world: x east, y north, z up (metres). An orientation is either a
quaternion (x, y, z, w) whose matrix columns are right, forward, up (what the
camera mod's ring takes), or the game's angles in radians: pitch (nose up),
roll (right side down) and yaw (the heading: 0 north, counter-clockwise),
applied yaw first, then pitch, then roll (Z-ROX's `basis_of` / `rotation_of`,
mirrored here).
"""
from __future__ import annotations

import math


def wrap(a: float) -> float:
    """An angle in (-pi, pi]."""
    a = math.fmod(a + math.pi, 2 * math.pi)
    if a <= 0:
        a += 2 * math.pi
    return a - math.pi


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def length(v):
    return math.sqrt(dot(v, v))


def basis_of(pitch: float, roll: float, yaw: float):
    """Rows right, forward, up of the game's angles (radians)."""
    sy, cy = math.sin(yaw), math.cos(yaw)
    sp, cp = math.sin(pitch), math.cos(pitch)
    sr, cr = math.sin(roll), math.cos(roll)
    forward = (-sy * cp, cy * cp, sp)
    right0 = (cy, sy, 0.0)
    up0 = cross(right0, forward)
    right = tuple(right0[i] * cr - up0[i] * sr for i in range(3))
    up = tuple(right0[i] * sr + up0[i] * cr for i in range(3))
    return right, forward, up


def heading_of(forward) -> float:
    return wrap(math.atan2(-forward[0], forward[1]))


def rotation_of(right, forward, up):
    """The game's angles (pitch, roll, yaw) of rows right, forward, up."""
    pitch = math.asin(max(-1.0, min(1.0, forward[2])))
    if abs(forward[0]) + abs(forward[1]) > 1e-4:
        yaw = heading_of(forward)
        roll = math.atan2(-right[2], up[2])
    else:                    # straight up or down: the heading says it all, right[2] and up[2] are only noise
        s = -1.0 if forward[2] > 0 else 1.0
        yaw, roll = heading_of((up[0] * s, up[1] * s, 0.0)), 0.0
    return pitch, roll, yaw


# ---------------------------------------------------------------- quaternions
def q_norm(q):
    n = math.sqrt(sum(v * v for v in q))
    return (0.0, 0.0, 0.0, 1.0) if n < 1e-12 else tuple(v / n for v in q)


def q_mul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz)


def q_conj(q):
    return (-q[0], -q[1], -q[2], q[3])


def q_cols(q):
    """The matrix columns of a quaternion (right, forward, up)."""
    x, y, z, w = q
    return ((1 - 2 * (y * y + z * z), 2 * (x * y + w * z), 2 * (x * z - w * y)),
            (2 * (x * y - w * z), 1 - 2 * (x * x + z * z), 2 * (y * z + w * x)),
            (2 * (x * z + w * y), 2 * (y * z - w * x), 1 - 2 * (x * x + y * y)))


def q_from_cols(c0, c1, c2):
    """The quaternion whose matrix columns are c0, c1, c2 (orthonormal)."""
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


def q_from_angles(pitch, roll, yaw):
    return q_from_cols(*basis_of(pitch, roll, yaw))


def q_angles(q):
    """(pitch, roll, yaw) in radians."""
    return rotation_of(*q_cols(q_norm(q)))


def q_rotate(q, v):
    """v (local right, forward, up) in the frame q turns to."""
    c = q_cols(q)
    return tuple(c[0][i] * v[0] + c[1][i] * v[1] + c[2][i] * v[2] for i in range(3))


def q_slerp(a, b, k):
    d = dot(a, b)
    if d < 0.0:
        b, d = tuple(-v for v in b), -d
    if d > 0.9995:
        return q_norm(tuple(x + (y - x) * k for x, y in zip(a, b)))
    ang = math.acos(max(-1.0, min(1.0, d)))
    s = math.sin(ang)
    wa, wb = math.sin((1 - k) * ang) / s, math.sin(k * ang) / s
    return q_norm(tuple(wa * x + wb * y for x, y in zip(a, b)))


def q_log(q):
    """The log of a unit quaternion, as a 3-vector (half the rotation vector)."""
    x, y, z, w = q
    s = math.sqrt(x * x + y * y + z * z)
    if s < 1e-9:
        return (0.0, 0.0, 0.0)
    a = math.atan2(s, w) / s
    return (x * a, y * a, z * a)


def q_exp(v):
    a = length(v)
    if a < 1e-9:
        return (0.0, 0.0, 0.0, 1.0)
    s = math.sin(a) / a
    return (v[0] * s, v[1] * s, v[2] * s, math.cos(a))


def q_align(qs):
    """The same rotations, each on the same side of the sphere as the one before."""
    out = []
    for q in qs:
        q = q_norm(q)
        if out and dot(out[-1], q) < 0:
            q = tuple(-v for v in q)
        out.append(q)
    return out


def squad_inner(prev, cur, nxt):
    """Shoemake's inner control point at `cur`, for a smooth turn through it."""
    inv = q_conj(cur)
    a = q_log(q_mul(inv, nxt))
    b = q_log(q_mul(inv, prev))
    return q_norm(q_mul(cur, q_exp(tuple(-(x + y) / 4.0 for x, y in zip(a, b)))))


def squad(q1, q2, s1, s2, k):
    return q_slerp(q_slerp(q1, q2, k), q_slerp(s1, s2, k), 2.0 * k * (1.0 - k))


# ---------------------------------------------------------------- curves
def hermite(p1, p2, m1, m2, s, span):
    """Cubic Hermite between p1 and p2 (tuples) with tangents m1, m2 per
    second over `span` seconds, at s in [0, 1]."""
    s2, s3 = s * s, s * s * s
    h00, h10 = 2 * s3 - 3 * s2 + 1, s3 - 2 * s2 + s
    h01, h11 = -2 * s3 + 3 * s2, s3 - s2
    return tuple(h00 * a + h10 * span * ma + h01 * b + h11 * span * mb
                 for a, b, ma, mb in zip(p1, p2, m1, m2))


def smoothstep(k: float) -> float:
    k = max(0.0, min(1.0, k))
    return k * k * (3 - 2 * k)
