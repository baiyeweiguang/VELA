"""Vector hidden-surface and hidden-line removal in projected (u, v, h) space.

An opaque convex face hides the intersection of its 2D footprint and the
half-space behind its depth plane. Subtract those regions from each source
primitive, never drawing the auxiliary edges created by clipping.
"""

from __future__ import annotations

import itertools
from dataclasses import dataclass

from .geometry import Vec, cross, dot, interval, lerp, mul, split, sub

Bounds = tuple[float, float, float, float]
# Ignore numerical slivers for identity only. They still participate in the
# original clipping, boundary cancellation and visibility tests.
_TRACE_AREA = 1e-7


def bounds(points):
    xs, ys, _ = zip(*points)
    return min(xs), min(ys), max(xs), max(ys)


def overlaps(a, b):
    return a[0] <= b[2] and b[0] <= a[2] and a[1] <= b[3] and b[1] <= a[3]


def uncovered(spans, end):
    """Complement of a union on [0,end], for straight edges and elliptic arcs."""
    start = 0.0
    for lo, hi in sorted(spans):
        if lo > start:
            yield start, lo
        start = max(hi, start)
    if start < end:
        yield start, end


def area(points):
    if len(points) < 3:
        return 0.0
    p = points[0]
    return sum(cross(sub(a, p), sub(b, p))[2] for a, b in itertools.pairwise(points))


@dataclass
class Face:
    points: list[Vec]
    box: Bounds
    edges: list
    depth: tuple
    index: int
    color: str | None
    source: int = 0

    @classmethod
    def create(cls, points, index, color):
        size = area(points)
        if abs(size) < 1e-12:
            return None
        if size < 0:
            points.reverse()
        edges = []
        for a, b in zip(points, points[1:] + points[:1]):
            dx, dy, _ = sub(b, a)
            if dx or dy:
                n = (-dy, dx, 0.0)
                edges.append((n, -dot(n, a)))
        origin = points[0]
        v = max(
            (
                cross(sub(a, origin), sub(b, origin))
                for a, b in itertools.pairwise(points)
            ),
            key=lambda c: abs(c[2]),
        )
        # At a point of the subject, positive distance means this face is nearer.
        n = mul(v, -1 / v[2])
        return cls(points, bounds(points), edges, (n, -dot(n, origin)), index, color)

    def distances(self, points):
        n, k = self.depth
        ds = [dot(n, p) + k for p in points]
        # Exact coplanarity must keep silhouette strokes and shared edges.
        tol = 1e-10 * max(abs(p[2]) for p in self.points + list(points))
        return [0.0 if abs(d) <= tol else d for d in ds]

    def subtract(self, points, index, charge, at):
        """Convex difference. Later input wins on coincident faces."""
        charge(at, len(points) + len(self.edges))
        ds = self.distances(points)
        if max(ds) <= 0 and (min(ds) < 0 or self.index < index):
            return [points], False
        inside = points
        fragments = []
        for n, k in self.edges:
            charge(at, len(inside))
            d = [dot(n, p) + k for p in inside]
            if max(d) <= 0:
                return [points], False
            if min(d) < 0:
                inside, outside = split(inside, d)
                fragments.append(outside)
        ds = self.distances(inside)
        if max(ds) <= 0 and (min(ds) < 0 or self.index < index):
            return [points], False
        if min(ds) < 0:
            inside, outside = split(inside, ds)
            fragments.append(outside)
        removed = area(inside)
        if removed <= 1e-12:
            return [points], False
        charge(at, len(fragments), sum(96 + 96 * len(poly) for poly in fragments))
        return [poly for poly in fragments if area(poly) > 1e-12], removed > _TRACE_AREA

    def covered(self, a, b):
        """Closed interval of a segment hidden by this face, except ties."""
        u, v = self.distances((a, b))
        if max(u, v) <= 0:
            return None
        span = interval(a, b, self.edges)
        if span:
            lo, hi = span
            if u < 0:
                lo = max(lo, u / (u - v))
            if v < 0:
                hi = min(hi, u / (u - v))
            if hi > lo:
                return lo, hi


class Tree:
    """Bounding volume hierarchy shared by faces, edges and anchors of a frame."""

    def __init__(self, faces):
        self.box = (
            min(f.box[0] for f in faces),
            min(f.box[1] for f in faces),
            max(f.box[2] for f in faces),
            max(f.box[3] for f in faces),
        )
        if len(faces) <= 8:
            self.items = faces
            self.children = ()
        else:
            axis = int(self.box[3] - self.box[1] > self.box[2] - self.box[0])
            faces = sorted(faces, key=lambda f: f.box[axis] + f.box[axis + 2])
            mid = len(faces) // 2
            self.items = ()
            self.children = (Tree(faces[:mid]), Tree(faces[mid:]))

    def query(self, box):
        if overlaps(box, self.box):
            for f in self.items:
                if overlaps(box, f.box):
                    yield f
            for child in self.children:
                yield from child.query(box)


class Visibility:
    def __init__(self, faces, charge, at):
        self.charge = charge
        n = len(faces)
        charge(at, n * n.bit_length(), n * 192)
        self.tree = Tree(faces) if faces else None

    def candidates(self, box):
        return self.tree.query(box) if self.tree else ()

    def surface(self, face, at, trace=None):
        first = len(trace) if trace is not None else 0
        pieces = [face.points]
        for other in self.candidates(face.box):
            if face is other:
                continue
            if not pieces:
                break
            cut = False
            fragments = []
            for p in pieces:
                parts, changed = other.subtract(p, face.index, self.charge, at)
                cut |= changed
                fragments.extend(parts)
            pieces = fragments
            if trace is not None and cut:
                self.charge(at, 1, 128)
                trace.append((face.source, -2, other.source, len(pieces)))
        if trace is not None:
            visible = sum(area(p) > _TRACE_AREA for p in pieces)
            if visible:
                self.charge(at, 1, 128)
                # A numerically tiny cut can split a face into large pieces
                # which cancel again in boundary(). It is still one source.
                count = visible if len(trace) > first else 1
                trace.append((face.source, -1, len(face.points), count))
            else:
                del trace[first:]
        return pieces

    def edge(self, a, b, at, trace=False):
        owners = {}
        spans = []
        for other in self.candidates(bounds((a, b))):
            self.charge(at, len(other.edges) + 1, 64)
            span = other.covered(a, b)
            if span:
                if span == (0.0, 1.0):
                    return
                if trace:
                    self.charge(at, 1, 128)
                    owners[span[0]] = owners[span[1]] = other.source
                spans.append(span)
        for lo, hi in uncovered(spans, 1.0):
            yield (
                lerp(a, b, lo),
                lerp(a, b, hi),
                owners.get(lo, -2) if lo else -2,
                owners.get(hi, -2) if hi != 1 else -2,
            )

    def visible(self, p, at):
        for other in self.candidates((p[0], p[1], p[0], p[1])):
            self.charge(at, len(other.edges) + 1)
            if other.distances([p])[0] > 0 and all(
                dot(n, p) + k >= 0 for n, k in other.edges
            ):
                return False
        return True
