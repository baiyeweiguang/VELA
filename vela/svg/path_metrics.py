"""Compile SVG path data into an arc-length index for repeated point queries."""

import math
from bisect import bisect_left
from cmath import isfinite
from itertools import pairwise

from ..common.errors import VelaError
from ..common.rotation import rotation, sincos
from .checks import path_commands
from .model import Attribute


def _norm(z):
    return math.hypot(z.real, z.imag)


def _bezier(start, end, first, second=None):
    # Use differences to keep the coefficients independent of the translation.
    u = first - start
    if second is None:
        a, b, c = 0j, end - first - u, 2 * u
    else:
        v = second - first
        a, b, c = (end - second - v) - (v - u), 3 * (v - u), 3 * u

    def point(t):
        return start + ((a * t + b) * t + c) * t

    def speed(t):
        return _norm((3 * a * t + 2 * b) * t + c)

    # A cubic can reverse twice between quadrature nodes. Start subdivision
    # where |P''| is smallest, between the two turns for a collinear cubic.
    turn = -(b / a).real / 3 if a else 0
    return point, speed, (0, turn, 1) if 0 < turn < 1 else (0, 1)


def _arc(start, end, rx, ry, degrees, large, sweep, at):
    # SVG endpoint-to-center conversion in unit-circle coordinates. The
    # half-chord length gives both the radius correction and the half-angle.
    # A residual cosine at 90° can dominate the minor radius of a thin arc.
    if degrees % 90 == 0:
        axis = 1j if degrees % 180 else 1 + 0j
    else:
        s, c = rotation(degrees)
        axis = complex(c, s)
    d = (start - end) * 0.5 * axis.conjugate()
    rx, ry = abs(rx), abs(ry)
    chord = complex(d.real / rx, d.imag / ry)
    h = _norm(chord)
    if not h or not math.isfinite(h):
        raise VelaError(at, "Path2D arc exceeds the numeric range", "E_SVG_PATH")
    unit = chord / h
    if h > 1:
        rx, ry, h = rx * h, ry * h, 1.0
    offset = math.sqrt((1 - h) * (1 + h))
    initial = unit * complex(h, -offset if large == sweep else offset)
    angle = 2 * math.asin(h)
    if large:
        angle = math.tau - angle
    if not sweep:
        angle = -angle

    def tangent(sin, cos):
        z = initial * complex(cos, sin)
        return complex(-rx * z.imag, ry * z.real)

    def point(t):
        # A chord from the exact start avoids subtracting a distant center.
        sin, cos = sincos(angle * t * 0.5)
        return start + axis * (tangent(sin, cos) * (2 * sin))

    def speed(t):
        if rx == ry:
            return rx * abs(angle)
        delta = angle * t
        return _norm(tangent(math.sin(delta), math.cos(delta))) * abs(angle)

    return point, speed, (0, 1)


def _integral(speed, a, b):
    # Five-point Gauss-Lobatto includes endpoints, detecting even a reversal
    # very close to an endpoint of an otherwise straight Bézier.
    m = (a + b) / 2
    d = (b - a) * math.sqrt(3 / 7) / 2
    return (b - a) * (
        (speed(a) + speed(b)) / 20
        + (speed(m - d) + speed(m + d)) * (49 / 180)
        + speed(m) * (16 / 45)
    )


def _intervals(vm, at, speed, a, b, length, depth=0):
    vm.charge(at, 10)
    m = (a + b) / 2
    left, right = _integral(speed, a, m), _integral(speed, m, b)
    if not math.isfinite(length) or not math.isfinite(left + right):
        raise VelaError(at, "Path2D curve length exceeds the numeric range", "E_SVG_PATH")
    if depth == 22 or abs(length - (left + right)) <= max(1e-10 * length, 4 * math.ulp(length)):
        yield a, m, left
        yield m, b, right
    else:
        yield from _intervals(vm, at, speed, a, m, left, depth + 1)
        yield from _intervals(vm, at, speed, m, b, right, depth + 1)


def _parameter(speed, a, b, length, fraction):
    """Invert only the selected interval, bracketing Newton steps at cusps."""
    low, high = a, b
    t = a + (b - a) * fraction
    target = fraction * length
    for _ in range(32):
        error = _integral(speed, a, t) - target
        if abs(error) <= 1e-12 * length:
            break
        if error < 0:
            low = t
        else:
            high = t
        slope = speed(t)
        guess = t - error / slope if slope else low
        t = guess if low < guess < high else (low + high) / 2
    return t


class Path2D:
    def __init__(self, vm, d: str, at: int):
        if not isinstance(d, str):
            raise VelaError(at, "Path2D expects an SVG path string", "E_TYPE")
        self.source = d
        vm.charge(at, 1 + len(d) // 8, 256)
        self._first = None
        self._lengths = [0.0]
        self._pieces = []
        start = subpath = control = 0j
        previous = ""
        for cmd, relative, args in path_commands(d, Attribute("d", d, at)):
            vm.charge(at, 1 + len(args), 128)
            origin = start if relative else 0j
            if cmd == "Z":
                end = subpath
            elif cmd == "H":
                end = complex(origin.real + args[0], start.imag)
            elif cmd == "V":
                end = complex(start.real, origin.imag + args[0])
            else:
                end = origin + complex(*args[-2:])
            if not isfinite(end):
                raise VelaError(at, "Path2D coordinates exceed the numeric range", "E_SVG_PATH")

            curve = None
            if cmd == "M":
                subpath = end
                if self._first is None:
                    self._first = end
            elif cmd in ("Q", "T", "C", "S"):
                if cmd in ("Q", "C"):
                    first = origin + complex(*args[:2])
                else:
                    family = ("Q", "T") if cmd == "T" else ("C", "S")
                    first = start + (start - control) if previous in family else start
                if cmd in ("Q", "T"):
                    control = first
                    curve = _bezier(start, end, first)
                else:
                    control = origin + complex(*args[-4:-2])
                    curve = _bezier(start, end, first, control)
            elif cmd == "A" and args[0] and args[1] and start != end:
                curve = _arc(start, end, *args[:5], at)

            if curve:
                point, speed, bounds = curve
                vm.charge(at, 5 * (len(bounds) - 1), 768)
                for low, high in pairwise(bounds):
                    length = _integral(speed, low, high)
                    for a, b, size in _intervals(vm, at, speed, low, high, length):
                        self._append(vm, at, size, start, end, point, speed, a, b)
            elif cmd != "M":
                self._append(vm, at, _norm(end - start), start, end)
            start, previous = end, cmd

    def _append(self, vm, at, length, start, end, point=None, speed=None, a=0, b=1):
        total = self._lengths[-1] + length
        if not math.isfinite(total):
            raise VelaError(at, "Path2D path length exceeds the numeric range", "E_SVG_PATH")
        if total > self._lengths[-1]:
            vm.capacity(len(self._pieces) + 1, at)
            vm.charge(at, size=192)
            self._lengths.append(total)
            self._pieces.append((start, end, point, speed, a, b, length))

    def getTotalLength(self) -> float:
        return self._lengths[-1]

    def getPointAtLength(self, s: float, at=0) -> dict:
        if type(s) not in (int, float) or not math.isfinite(s):
            raise VelaError(at, "getPointAtLength expects a finite distance", "E_TYPE")
        if self._first is None:
            raise VelaError(at, "getPointAtLength cannot sample an empty path", "E_TYPE")
        p = self._first
        s = min(s, self.getTotalLength())
        if s > 0:
            # Exact subpath boundaries belong to the preceding segment.
            i = bisect_left(self._lengths, s)
            start, end, point, speed, a, b, length = self._pieces[i - 1]
            prev = self._lengths[i - 1]
            fraction = (s - prev) / (self._lengths[i] - prev)
            if fraction == 1 and b == 1:
                p = end
            elif point is None:
                p = start + (end - start) * fraction
            else:
                p = point(_parameter(speed, a, b, length, fraction))
            if not isfinite(p):
                raise VelaError(at, "Path2D sample coordinates exceed the numeric range", "E_SVG_PATH")
        return {"x": p.real, "y": p.imag}
