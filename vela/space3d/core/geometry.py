"""3D coordinates, affine transforms and clipping before perspective division."""

from __future__ import annotations

import math
import re
from dataclasses import dataclass, replace

from ...common.errors import VelaError
from ...common.rotation import rotation
from ...vm.values import DECIMAL

Vec = tuple[float, float, float]
X, Y, Z = (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)
ZERO = (0.0, 0.0, 0.0)
IDENTITY = (X, Y, Z, ZERO)


def invalid(at, message):
    return VelaError(at, message, "E_3D")


def scalar(value, at):
    if isinstance(value, str) and DECIMAL.fullmatch(value.strip()):
        value = float(value)
    if not isinstance(value, float) or not math.isfinite(value) or abs(value) > 1e24:
        raise invalid(at, "3D parameters must be finite numbers with absolute value at most 1e24")
    return value


def vector(value, at, n=3):
    if isinstance(value, str):
        value = re.split(r"[\s,]+", value.strip())
    if not isinstance(value, (list, tuple)) or len(value) != n:
        raise invalid(at, f"Expected {n} coordinate components")
    return tuple(scalar(x, at) for x in value)


def add(a, b):
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def mul(a, s):
    return (a[0] * s, a[1] * s, a[2] * s)


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def lerp(a, b, t):
    return add(mul(a, 1 - t), mul(b, t))


def unit(v, at):
    length = math.hypot(*v)
    if length < 1e-30 or not math.isfinite(length):
        raise invalid(at, "Degenerate direction vector. Check the view direction, up vector, light direction or face vertices")
    return mul(v, 1 / length)


def rotate(v, axis, angle):
    s, c = rotation(angle)
    return add(add(mul(v, c), mul(cross(axis, v), s)), mul(axis, dot(axis, v) * (1 - c)))


def linear(m, p):
    return add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]))


def apply(m, p, at):
    q = add(linear(m, p), m[3])
    if not max(map(abs, q)) <= 1e24 or not all(map(math.isfinite, q)):
        raise invalid(at, "Transformed coordinates exceed the 3D coordinate range")
    return q


TRANSFORM = re.compile(r"\s*(translate|scale|rotate[XYZ]|matrix3d)\s*\(([^()]*)\)\s*")


def _integer_column(column):
    # Binary64 denominators are powers of two. Clearing them per column
    # makes the singularity test exact, even with tiny scales or cancellation.
    ratios = [x.as_integer_ratio() for x in column]
    scale = max(d for _, d in ratios)
    return tuple(n * (scale // d) for n, d in ratios)


def _matrix_values(values, at):
    if isinstance(values, str):
        values = re.split(r"\s*,\s*|\s+", values.strip(), maxsplit=16)
    elif len(values) != 16 or not all(isinstance(x, float) for x in values):
        raise invalid(at, "A 3D transform matrix requires 16 numbers in column-major order")
    return vector(values, at, 16)


def affine(values, at):
    """Freeze a column-major 4x4 matrix into the kernels' four XYZ columns."""
    return _affine(_matrix_values(values, at), at)


def _affine(data, at):
    if data[3::4] != (0, 0, 0, 1):
        raise invalid(at, "The last row of a 3D affine matrix must be 0 0 0 1. Perspective transforms are unsupported")
    x, y, z, p = (data[i : i + 3] for i in range(0, 16, 4))
    if not dot(cross(_integer_column(x), _integer_column(y)), _integer_column(z)):
        raise invalid(at, "3D affine matrix is not invertible")
    return x, y, z, p


def compose(parent, local, at):
    if parent is IDENTITY:
        return local
    cols = tuple(linear(parent, v) for v in local[:3])
    if not all(abs(x) <= 1e24 for c in cols for x in c):
        raise invalid(at, "Transform matrix is out of range")
    return (*cols, apply(parent, local[3], at))


def transform_tokens(text, at):
    """Parse one operation at a time, preserving error order in both kernels."""
    i = 0
    while i < len(text):
        match = TRANSFORM.match(text, i)
        if not match:
            raise invalid(
                at, "transform supports translate, scale, rotateX, rotateY, rotateZ and matrix3d"
            )
        i = match.end()
        op, body = match.groups()
        if op == "matrix3d":
            yield op, _matrix_values(body, at)
        elif op == "translate":
            yield op, vector(body, at)
        elif op == "scale":
            parts = re.split(r"[\s,]+", body.strip())
            yield op, vector(parts * 3 if len(parts) == 1 else parts, at)
        else:
            yield op, scalar(body, at)


def transform(parent, text, at):
    """Affine matrices stored by column. As in SVG, the rightmost acts first."""
    m = parent
    for op, value in transform_tokens(text, at):
        if op == "matrix3d":
            m = compose(m, _affine(value, at), at)
            continue
        if op == "translate":
            m = (*m[:3], apply(m, value, at))
        elif op == "scale":
            if 0 in value:
                raise invalid(at, "3D scale factors cannot be zero")
            m = (*(mul(c, f) for c, f in zip(m, value)), m[3])
        else:
            axis = (X, Y, Z)["XYZ".index(op[-1])]
            m = (*(linear(m, rotate(v, axis, value)) for v in (X, Y, Z)), m[3])
        if not all(abs(x) <= 1e24 for c in m for x in c):
            raise invalid(at, "Transform matrix is out of range")
    return m


def normal(points, at):
    """Validate a planar convex perimeter, including winding and self crossings."""
    p = points[0]
    edges = [sub(b, a) for a, b in zip(points, points[1:] + points[:1])]
    if any(math.hypot(*e) < 1e-15 for e in edges):
        raise invalid(at, "Adjacent face vertices coincide")
    n = unit(
        max(
            (cross(a, b) for a, b in zip(edges, edges[1:] + edges[:1])),
            key=lambda v: dot(v, v),
        ),
        at,
    )
    if len(points) > 3:
        size = max(math.hypot(*e) for e in edges)
        if any(abs(dot(n, sub(q, p))) > size * 1e-8 for q in points):
            raise invalid(at, "Face vertices are not coplanar. Triangulate the face first")
        turn = 0.0
        for a, b in zip(edges, edges[1:] + edges[:1]):
            angle = math.atan2(dot(n, cross(a, b)), dot(a, b))
            if angle < -1e-9 or abs(angle) >= math.pi - 1e-12:
                raise invalid(at, "Expected a convex face. Split concave faces into triangles")
            turn += angle
        if abs(turn - 2 * math.pi) > 1e-6:
            raise invalid(at, "Face vertices form a self-intersecting boundary")
    return n


@dataclass(frozen=True)
class Camera:
    eye: Vec
    target: Vec
    up: Vec
    near: float
    far: float
    at: int
    calls: tuple = ()

    def basis(self):
        f = unit(sub(self.target, self.eye), self.at)
        side = cross(f, self.up)
        if math.hypot(*side) < 1e-12:
            raise invalid(self.at, "Camera up vector cannot be parallel to the view direction")
        r = unit(side, self.at)
        return r, cross(r, f), f

    def orbit(self, degrees):
        relative = rotate(sub(self.eye, self.target), self.up, degrees)
        return replace(self, eye=add(self.target, relative))


@dataclass(frozen=True)
class Lens:
    fx: float
    fy: float
    cx: float
    cy: float
    ortho: bool


def interval(a, b, planes):
    """Return the interval inside all half spaces, or None."""
    lo, hi = 0.0, 1.0
    for n, k in planes:
        u, v = dot(n, a) + k, dot(n, b) + k
        if u < 0 and v < 0:
            return None
        if u < 0:
            lo = max(lo, u / (u - v))
        if v < 0:
            hi = min(hi, u / (u - v))
        if lo >= hi:
            return None
    return lo, hi


def split(points, distances):
    """Split a convex loop at a plane. Both parts share the same cut vertices."""
    inside, outside = [], []
    a, u = points[-1], distances[-1]
    for b, v in zip(points, distances):
        if u < 0 < v or v < 0 < u:
            cut = lerp(a, b, u / (u - v))
            inside.append(cut)
            outside.append(cut)
        if v >= 0:
            inside.append(b)
        if v <= 0:
            outside.append(b)
        a, u = b, v
    return inside, outside


class View:
    def __init__(self, camera, lens, viewport):
        self.camera = camera
        self.axes = camera.basis()
        self.lens = lens
        self.viewport = viewport
        self.planes = [(Z, -camera.near), (mul(Z, -1), camera.far)]
        if viewport:
            x, y, w, h = viewport
            for axis, margin in (
                (mul(X, lens.fx), lens.cx - x),
                (mul(X, -lens.fx), x + w - lens.cx),
                (mul(Y, -lens.fy), lens.cy - y),
                (mul(Y, lens.fy), y + h - lens.cy),
            ):
                self.planes.append(
                    (axis, margin) if lens.ortho else (add(axis, mul(Z, margin)), 0.0)
                )

    def local(self, p):
        d = sub(p, self.camera.eye)
        return tuple(dot(axis, d) for axis in self.axes)

    def project(self, p):
        # h is affine over a projected face and increases toward the camera.
        x, y, z = p
        lens = self.lens
        if z <= 0:
            raise invalid(self.camera.at, "Insufficient precision at the near clipping plane. Rescale the coordinates")
        k = 1.0 if lens.ortho else 1 / z
        return (
            lens.cx + lens.fx * x * k,
            lens.cy - lens.fy * y * k,
            -z if lens.ortho else k,
        )

    def polygon(self, points):
        for n, k in self.planes:
            d = [dot(n, p) + k for p in points]
            if min(d) < 0:
                points, _ = split(points, d)
                if len(points) < 3:
                    return []
        return [self.project(p) for p in points]

    def segment(self, a, b):
        span = interval(a, b, self.planes)
        if span:
            return tuple(self.project(lerp(a, b, t)) for t in span)

    def contains(self, p):
        return all(dot(n, p) + k >= 0 for n, k in self.planes)
