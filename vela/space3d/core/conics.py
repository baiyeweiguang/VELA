"""Analytical projection and visibility of planar circles and ellipses."""

from __future__ import annotations

import math
from dataclasses import dataclass
from math import tau

from ...svg.path_encoding import fmt
from .geometry import Vec, X, Y, Z, add, dot, mul, sub
from .occlusion import uncovered
from .paths import xy

FULL = [(0.0, tau)]


def project(view, oval, digits):
    """Return C + U cos(t) + V sin(t) in (screen x, screen y, depth).

    In perspective, start with a point s on the unit circle. Its image is
    P + B s/(1 + q.s), including reciprocal depth as a third coordinate.
    Completing the square for s/(1 + q.s) gives center -q/d and squared
    axis matrix (I + q qᵀ/d)/d, d = 1 - q.q. Use its symmetric square root
    to get an affine parametrization without fitting or sampling the curve.
    """
    center, u, v = oval
    c = view.local(center)
    u, v = (tuple(dot(axis, vec) for axis in view.axes) for vec in (u, v))
    lens = view.lens
    depth_radius = math.hypot(u[2], v[2])
    if c[2] + depth_radius < view.camera.near or c[2] - depth_radius > view.camera.far:
        return None
    if lens.ortho:
        p = (lens.cx + lens.fx * c[0], lens.cy - lens.fy * c[1], -c[2])
        a, b = ((lens.fx * x, -lens.fy * y, -z) for x, y, z in (u, v))
    else:
        if c[2] <= depth_radius:
            return None  # The camera plane intersects the conic.
        q, r = u[2] / c[2], v[2] / c[2]
        d = 1 - q * q - r * r
        if d < 1e-12:
            return None
        root = math.sqrt(d)
        # Defer the principal point offset until after the perspective divide.
        p = (lens.fx * c[0] / c[2], -lens.fy * c[1] / c[2], 1 / c[2])
        a, b = (
            sub((lens.fx * x / c[2], -lens.fy * y / c[2], 0), mul(p, z / c[2]))
            for x, y, z in (u, v)
        )
        shift = mul(add(mul(a, q), mul(b, r)), 1 / d)
        p = add(sub(p, shift), (lens.cx, lens.cy, 0))
        a = add(mul(a, 1 / root), mul(shift, q / (1 + root)))
        b = add(mul(b, 1 / root), mul(shift, r / (1 + root)))

    # Eigenvectors of [a b][a b]ᵀ give the SVG axes. Use the determinant
    # for the smaller radius to avoid cancellation near an edge-on view.
    xx = a[0] ** 2 + b[0] ** 2
    yy = a[1] ** 2 + b[1] ** 2
    cross = a[0] * a[1] + b[0] * b[1]
    det = a[0] * b[1] - a[1] * b[0]
    major = math.sqrt((xx + yy + math.hypot(xx - yy, 2 * cross)) / 2)
    if not major or not math.isfinite(major) or abs(det) <= 1e-12 * major**2:
        return None
    minor = abs(det) / major
    if not round(minor, digits):
        return None
    angle = math.degrees(math.atan2(2 * cross, xx - yy)) / 2
    return Ellipse(p, a, b, major, minor, angle, int(det > 0))


def positive(c, a, b):
    """Angular intervals satisfying c + a cos(t) + b sin(t) > 0."""
    radius = math.hypot(a, b)
    if c <= -radius:
        return []
    if c >= radius:
        return FULL
    half = math.acos(-c / radius)
    start = (math.atan2(b, a) - half) % tau
    end = start + 2 * half
    if end <= tau:
        return [(start, end)]
    return [(0.0, end - tau), (start, tau)]


def clip_planes(view):
    """Outward half-spaces in screen coordinates, including near and far."""
    cam = view.camera
    near, far = (-cam.near, -cam.far) if view.lens.ortho else (1 / cam.near, 1 / cam.far)
    yield Z, -near
    yield mul(Z, -1), far
    if view.viewport:
        x, y, w, h = view.viewport
        yield X, -x - w
        yield mul(X, -1), x
        yield Y, -y - h
        yield mul(Y, -1), y


@dataclass(frozen=True)
class Ellipse:
    center: Vec
    a: Vec
    b: Vec
    rx: float
    ry: float
    angle: float
    sweep: int

    @property
    def box(self):
        x, y, _ = self.center
        w, h = (math.hypot(self.a[i], self.b[i]) for i in (0, 1))
        return x - w, y - h, x + w, y + h

    def point(self, t):
        return add(self.center, add(mul(self.a, math.cos(t)), mul(self.b, math.sin(t))))

    def plane(self, n, k):
        return dot(n, self.center) + k, dot(n, self.a), dot(n, self.b)

    def clipped(self, view):
        return [span for plane in clip_planes(view) for span in positive(*self.plane(*plane))]

    def covered(self, face, charge, at):
        charge(at, len(face.points) + 1)
        c, a, b = self.plane(*face.depth)
        scale = max(abs(self.center[2]), max(abs(p[2]) for p in face.points))
        if c + math.hypot(a, b) <= 1e-10 * scale:
            return []
        spans = positive(c, a, b)
        for plane in face.edges:
            charge(at, len(spans))
            allowed = positive(*self.plane(*plane))
            if allowed == FULL:
                continue
            spans = [
                (max(l, x), min(r, y)) for l, r in spans for x, y in allowed if l < y and x < r
            ]
            if not spans:
                break
        return spans

    def visible(self, clipped, vis, at):
        hidden = list(clipped)
        for face in vis.candidates(self.box):
            spans = self.covered(face, vis.charge, at)
            if spans == FULL:
                return []
            vis.charge(at, len(spans), 96 * len(spans))
            hidden.extend(spans)
        arcs = list(uncovered(hidden, tau))
        # A crossing of the parameter seam is not a second stroke.
        if len(arcs) > 1 and arcs[0][0] == 0 and arcs[-1][1] == tau:
            start, _ = arcs.pop()
            arcs[0] = (start, arcs[0][1] + tau)
        return arcs

    def attributes(self, kind, digits):
        x, y = (fmt(v, digits) for v in self.center[:2])
        attrs = {"cx": x, "cy": y}
        rx, ry, angle = fmt(self.rx, digits), fmt(self.ry, digits), fmt(self.angle)
        if rx == ry and kind == "circle":
            return dict(attrs, r=rx)
        if angle in ("90", "-90"):
            rx, ry = ry, rx
        elif angle != "0" and rx != ry:
            attrs["transform"] = f"rotate({angle} {x} {y})"
        return dict(attrs, rx=rx, ry=ry)

    def path(self, arcs, digits):
        # Avoid diametrically opposite endpoints. Tiny rounding errors near
        # 180 degrees otherwise cause SVG to shift the center or rescale radii.
        rx, ry = fmt(self.rx, digits), fmt(self.ry, digits)
        angle = fmt(self.angle) if rx != ry else "0"
        command = f"A{rx} {ry} {angle} 0 {self.sweep} "
        parts = []
        for start, end in arcs:
            n = math.ceil((end - start) * 3 / tau)
            first = last = xy(self.point(start), digits)
            curve = []
            for k in range(1, n + 1):
                p = xy(self.point(start + (end - start) * k / n), digits)
                if k == n and arcs == FULL:
                    p = first
                if p != last:
                    curve.append(command + p)
                    last = p
            if curve:
                parts.extend(("M" + first, *curve))
                if arcs == FULL:
                    parts.append("Z")
        return "".join(parts)
