"""Interpolate captured world poses without revisiting any VELA expression."""

from __future__ import annotations

import math
from dataclasses import replace

from ...common.errors import VelaError
from .geometry import Lens, cross, dot, lerp, linear, mul, rotate, sub, unit


def _factors(matrix):
    """QR with a proper rotation. The final diagonal carries any reflection."""
    a, b, c, _ = matrix
    x = unit(a, 0)
    z = unit(cross(x, b), 0)
    y = cross(z, x)
    sy, sz = dot(y, b), dot(z, c)
    if sy <= math.hypot(*b) * 1e-12 or abs(sz) <= math.hypot(*c) * 1e-12:
        return None
    return (x, y, z), (
        (math.hypot(*a), 0.0, 0.0),
        (dot(x, b), sy, 0.0),
        (dot(x, c), dot(y, c), sz),
    )


def _orientation(a, b, t):
    """Rotate basis a by a fraction of the shortest rotation b @ a.T."""
    if a == b:
        return a
    (xx, yx, zx), (xy, yy, zy), (xz, yz, zz) = (linear(b, row) for row in zip(*a))
    # Recover the relative quaternion up to a common scale, choosing a
    # well-conditioned component even for rotations close to half a turn.
    if xx + yy + zz > 0:
        w, axis = 1 + xx + yy + zz, (zy - yz, xz - zx, yx - xy)
    elif xx >= yy and xx >= zz:
        w, axis = zy - yz, (1 + xx - yy - zz, xy + yx, xz + zx)
    elif yy >= zz:
        w, axis = xz - zx, (xy + yx, 1 + yy - xx - zz, yz + zy)
    else:
        w, axis = yx - xy, (xz + zx, yz + zy, 1 + zz - xx - yy)
    length = math.hypot(*axis)
    if length < 1e-15:
        return a
    # At a half-turn both arcs are equally short. Keep the positive
    # dominant component chosen above instead of letting roundoff select it.
    if abs(w) <= 1e-15:
        w = 0.0
    angle = 2 * math.degrees(math.atan2(length, abs(w))) * t
    axis = mul(axis, (-1 if w < 0 else 1) / length)
    return tuple(rotate(v, axis, angle) for v in a)


def _matrix(a, b, t):
    position = a[3] if a[3] == b[3] else lerp(a[3], b[3], t)
    if a[:3] == b[:3]:
        if not dot(cross(a[0], a[1]), a[2]):
            return None
        return (*a[:3], position)
    left, right = _factors(a), _factors(b)
    if not left or not right or (left[1][2][2] < 0) != (right[1][2][2] < 0):
        return None
    rotation = _orientation(left[0], right[0], t)
    cols = tuple(linear(rotation, lerp(x, y, t)) for x, y in zip(left[1], right[1]))
    if any(abs(k) > 1e24 for c in cols for k in c):
        return None
    return (*cols, position)


def _camera(a, b, t):
    if a == b:
        return a
    f0, f1 = unit(sub(a.target, a.eye), a.at), unit(sub(b.target, b.eye), b.at)
    if dot(f0, f1) <= -1 + 1e-14 or dot(a.up, b.up) <= -1 + 1e-14:
        return None
    camera = replace(
        a,
        eye=lerp(a.eye, b.eye, t),
        target=lerp(a.target, b.target, t),
        up=unit(lerp(a.up, b.up, t), a.at),
        near=a.near * (1 - t) + b.near * t,
        far=a.far * (1 - t) + b.far * t,
    )
    if camera.near >= camera.far:
        return None
    camera.basis()
    return camera


def mix(scene, i, fraction):
    """Return a pre-orbit (camera, lens, matrices) or None for an unsafe cut.

    The fraction is local to [i, i+1]. Shared group tracks stay shared, both
    during interpolation and when the resulting pose goes to the native kernel.
    """
    t = fraction
    camera, lens = scene.camera, scene.lens
    matrices = []
    cache = {}
    try:
        if scene.cameras:
            camera = _camera(scene.cameras[i], scene.cameras[i + 1], t)
            if camera is None:
                return None
        if scene.lenses:
            a, b = scene.lenses[i], scene.lenses[i + 1]
            if a.ortho != b.ortho:
                return None
            lens = Lens(
                a.fx * (1 - t) + b.fx * t,
                a.fy * (1 - t) + b.fy * t,
                a.cx * (1 - t) + b.cx * t,
                a.cy * (1 - t) + b.cy * t,
                a.ortho,
            )
            if min(lens.fx, lens.fy) <= 0:
                return None
        for shape in scene.shapes:
            track = shape.motion
            if track is None:
                matrices.append(None)
                continue
            key = id(track)
            if key not in cache:
                matrix = _matrix(track[i], track[i + 1], t)
                if matrix is None:
                    return None
                cache[key] = matrix
            matrices.append(cache[key])
    except VelaError:
        # Degenerate vector or camera basis at an internally tested pose.
        return None
    return camera, lens, tuple(matrices)
