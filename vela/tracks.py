"""Encoding and optional error-bounded reduction of projected SMIL samples."""

from __future__ import annotations

import math
from dataclasses import dataclass
from itertools import pairwise

from .path_encoding import encode, read_path
from .paths import fmt
from .values import decimal


@dataclass
class Track:
    values: list[str]
    times: list[str] | None
    discrete: bool

    def cost(self):
        # These values are compiler-generated ASCII and need no XML escaping.
        size = sum(map(len, self.values)) + len(self.values) - 1
        if self.times:
            size += len(' keyTimes=""') + sum(map(len, self.times)) + len(self.times) - 1
        return size + (len(' calcMode="discrete"') if self.discrete else 0)


def _times(n, discrete):
    # Discrete sampling already has a six-place clock. The implicit linear
    # clock uses i/n, so don't quantize it when introducing explicit keys.
    t = [fmt(i / n) if discrete else repr(i / n) for i in range(1, n)]
    return ["0", *(s.removeprefix("0") for s in t), "1"]


def _holds(values, times, discrete):
    """Retain the exit of a linear plateau and the final frozen pose."""
    keep = [0]
    for i in range(1, len(values) - 1):
        if values[i] != values[i - 1] or (not discrete and values[i] != values[i + 1]):
            keep.append(i)
    keep.append(len(values) - 1)
    return Track([values[i] for i in keep], [times[i] for i in keep], discrete)


def _fit(vm, at, points, ticks, start, stop, tolerance):
    """Time-based RDP. Check each corresponding vertex, not just the centroid."""
    keep = [start]
    stack = [(start, stop)]
    while stack:
        left, right = stack.pop()
        if left == right:
            continue
        a, b = points[left], points[right]
        span = ticks[right] - ticks[left]
        bound = tolerance * span
        worst = bound * bound
        split = None
        vm.charge(at, 1 + (right - left - 1) * len(a))
        for i in range(left + 1, right):
            w = ticks[i] - ticks[left]
            v = points[i]
            for k in range(0, len(a), 2):
                dx = (v[k] - a[k]) * span - (b[k] - a[k]) * w
                dy = (v[k + 1] - a[k + 1]) * span - (b[k + 1] - a[k + 1]) * w
                error = dx * dx + dy * dy
                if error > worst:
                    worst, split = error, i
        if split is None:
            keep.append(right)
        else:
            # Bound worst-case work on a long series of asymmetric spikes.
            if min(split - left, right - split) * 16 < right - left:
                split = (left + right) // 2
            stack.extend(((split, right), (left, split)))
    return keep


def _flipped(commands, a, b):
    """A reversed edge may indicate a newly clipped or reordered contour."""
    k = 0
    for op in commands:
        if op == "Z":
            continue
        if op == "L":
            dx, dy = a[k] - a[k - 2], a[k + 1] - a[k - 1]
            if dx * (b[k] - b[k - 2]) + dy * (b[k + 1] - b[k - 1]) <= 0:
                return True
        k += 2
    return False


def _runs(paths, tolerance):
    """Split at visibility changes, contour changes and isolated location jumps."""
    jumps = []
    for a, b in pairwise(paths):
        if a.commands != b.commands or _flipped(a.commands, a.points, b.points):
            jumps.append(None)
        else:
            jumps.append(max(abs(x - y) for x, y in zip(a.points, b.points)))
    start = 0
    for i, jump in enumerate(jumps):
        if jump is not None:
            neighbors = [
                d for j in (i - 1, i + 1) if 0 <= j < len(jumps) and (d := jumps[j]) is not None
            ]
            if neighbors and jump <= 4 * max(tolerance, *neighbors):
                continue
        yield start, i
        start = i + 1
    yield start, len(paths) - 1


def _motion(vm, at, paths, times, discrete, digits):
    tolerance = vm.visual_error * 10**digits
    points = [p.points for p in paths]
    end = len(points) - 1
    ticks = [round(float(t) * 1_000_000) for t in times] if discrete else range(end + 1)
    runs = _runs(paths, tolerance) if discrete else [(0, end)]
    keys, values = [], []
    for left, right in runs:
        keep = _fit(vm, at, points, ticks, left, right, tolerance)
        # Adjacent identical times force an instantaneous cut between runs.
        # The outgoing path remains stationary up to that boundary.
        if right < end and len(keep) > 1 and points[keep[-1]] == points[keep[-2]]:
            keep.pop()
        shapes = encode([paths[i] for i in keep], digits)
        keys.extend(times[i] for i in keep)
        values.extend(shapes)
        if right < end:
            keys.append(times[right + 1])
            values.append(shapes[-1])
    return Track(values, keys, False)


def _read(vm, at, values, digits, authored=False):
    # Bound temporary path tables before parsing. Arcs can alternate with
    # clipped polygons and must keep their original command and sweep flags.
    size = sum(map(len, values))
    vm.charge(at, len(values) + size // 8, len(values) * 96 + size * 4)
    if any("A" in v for v in values):
        return None
    vertices = size // 3 if authored else sum(v.count("M") + v.count("L") for v in values)
    vm.charge(at, vertices * 4, vertices * 384)
    paths = [read_path(v, digits, authored=authored) for v in values]
    return paths if all(paths) else None


def static_path(vm, at, value, *, authored=False):
    digits = 6 if authored else vm.projection_digits
    paths = _read(vm, at, [value], digits, authored)
    if not paths:
        return None if authored else value
    return encode(paths, digits)[0]


def optimize_track(vm, at, attr, values, continuous, *, authored=False, allow_fit=True,
                   times=None, aligned_uniform=False):
    """Select the cheapest legal encoding, comparing whole SMIL attributes."""
    n = len(values) - 1
    # Keep authored clocks, equal-time cuts and adaptive samples intact.
    # Collapse identical holds before parsing paths. Select the original
    # aligned timestamps by index, never redistribute the remaining keys.
    explicit = times is not None
    vm.charge(at, n, (n + 1) * 128)
    if (explicit and aligned_uniform and not authored and not continuous
            and all(a < b for a, b in pairwise(times))):
        held = _holds(values, times, True)
        values, times = held.values, held.times
    times = [decimal(t) for t in times] if explicit else _times(n, not continuous)
    digits = 6 if authored else vm.projection_digits
    encoded, paths = values, None
    if attr == "d" and continuous and explicit:
        # An equal-time cut has no interpolated edge. Optimize either side
        # independently, preserving arcs and other unsupported runs verbatim.
        cuts = [i for i, (a, b) in enumerate(pairwise(times), 1) if a == b]
        encoded = []
        for start, stop in pairwise([0, *cuts, len(values)]):
            run = values[start:stop]
            segment = _read(vm, at, run, digits, authored)
            if segment and all(p.commands == segment[0].commands for p in segment):
                run = encode(segment, digits)
            encoded.extend(run)
    elif attr == "d":
        paths = _read(vm, at, values, digits, authored)
        if continuous and paths and any(p.commands != paths[0].commands for p in paths):
            paths = None
        if authored and not paths:
            return None
        if paths:
            if continuous:
                encoded = encode(paths, digits)
            else:
                encoded = [encode([p], digits)[0] for p in paths]
    best = Track(encoded, times if explicit or not continuous else None, not continuous)
    if not explicit and any(a == b for a, b in pairwise(encoded)):
        held = _holds(encoded, times, not continuous)
        if held.cost() < best.cost():
            best = held
    if vm.optimization == 2 and allow_fit and not explicit:
        candidate = None
        if paths:
            candidate = _motion(vm, at, paths, times, not continuous, digits)
        elif continuous and attr in ("x", "y", "cx", "cy"):
            # Bound both scalar channels together by the Euclidean tolerance.
            points = [(float(v), 0) for v in values]
            keep = _fit(vm, at, points, range(n + 1), 0, n, vm.visual_error / math.sqrt(2))
            candidate = Track([values[i] for i in keep], [times[i] for i in keep], False)
        if candidate and candidate.cost() < best.cost():
            best = candidate
            vm.svg_stats["fitted_tracks"] += 1
    if authored and not explicit and best.cost() >= sum(map(len, values)) + n:
        best = Track(values, None, False)
    vm.svg_stats["tracks"] += 1
    vm.svg_stats["input_keys"] += n + 1
    vm.svg_stats["output_keys"] += len(best.values)
    return best
