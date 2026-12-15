"""Infer attachment in model space, before a camera can hide the evidence."""

from __future__ import annotations

import math
from collections import defaultdict
from copy import copy
from dataclasses import dataclass, replace
from itertools import pairwise

from ...svg.matrix import Matrix, MatrixError
from .geometry import apply, sub


class Components:
    def __init__(self, size):
        self.parents = list(range(size))

    def find(self, i):
        while self.parents[i] != i:
            self.parents[i] = self.parents[self.parents[i]]
            i = self.parents[i]
        return i

    def link(self, i, j):
        a, b = self.find(i), self.find(j)
        self.parents[max(a, b)] = min(a, b)


def _matrix(pose):
    x, y, z, p = pose
    return Matrix((*x, 0, *y, 0, *z, 0, *p, 1))


def _motion(vm, shape):
    """Cancel a fixed local transform. A shared camera is never motion evidence."""
    track = shape.motion
    vm.charge(shape.at, 32 * len(track), 768 * len(track))
    try:
        inverse = _matrix(track[0]).inverse()
        return tuple(
            tuple(round(v, 10) for v in (_matrix(pose) * inverse).values)
            for pose in track[1:]
        )
    except MatrixError:
        # Never infer a relationship from an ill-conditioned inverse.
        return id(track)


def _rounded(point):
    return tuple(round(a, 9) for a in point)


def _support(a, b):
    """Canonical infinite line and interval, also for one-to-many mesh seams."""
    d = sub(b, a)
    axis = max(range(3), key=lambda i: abs(d[i]))
    if abs(d[axis]) <= 1e-10:
        return None
    direction = tuple(x / d[axis] for x in d)
    origin = tuple(x - a[axis] * u for x, u in zip(a, direction))
    return (
        (axis, _rounded(direction), _rounded(origin)),
        min(a[axis], b[axis]),
        max(a[axis], b[axis]),
    )


def _bounds(points, pad=0):
    return tuple((min(xs) - pad, max(xs) + pad) for xs in zip(*points))


def _overlap(a, b):
    return all(x <= v and u <= y for (x, y), (u, v) in zip(a, b))


def _width(shape):
    try:
        width = float(shape.style.get("stroke-width", "1").removesuffix("px"))
        if math.isfinite(width) and width >= 0:
            return width
    except ValueError:
        pass
    return 1.0


def _nearby(vm, scene, parts, points):
    """Link contacts whose endpoint footprints overlap at the reference scale."""
    if len(points) < 2:
        return
    vm.charge(scene.at, len(points) * len(points).bit_length())
    bounds = _bounds([p for p, _, _ in points])
    axis = max(range(3), key=lambda i: bounds[i][1] - bounds[i][0])
    points.sort(key=lambda p: p[0][axis])
    reach = max(w for _, w, _ in points)
    for k, (a, w, i) in enumerate(points):
        for j in range(k + 1, len(points)):
            b, r, other = points[j]
            if b[axis] - a[axis] > w + reach:
                break
            vm.charge(scene.shapes[i].at)
            if math.dist(a, b) <= w + r:
                parts.link(i, other)


def _attach(vm, scene, parts, boxes, ids, painted, ends):
    # Scope narrows the search. It is not sufficient to bind unrelated objects.
    _nearby(vm, scene, parts, [p for i in ids for p in ends.get(i, ())])
    solids = sorted((i for i in ids if i in painted), key=lambda i: boxes[i][0][0])
    if not solids:
        return
    vm.charge(scene.at, len(ids) * len(ids).bit_length())
    active = []
    next_solid = 0
    for i in sorted(ids, key=lambda k: boxes[k][0][0]):
        low, high = boxes[i][0]
        while next_solid < len(solids) and boxes[solids[next_solid]][0][0] <= high:
            active.append(solids[next_solid])
            next_solid += 1
        vm.charge(scene.shapes[i].at, 1 + len(active))
        active = [j for j in active if boxes[j][0][1] >= low]
        for j in active:
            if i != j and _overlap(boxes[i], boxes[j]):
                parts.link(i, j)


def assemblies(vm, scene, pinned):
    """Return shape -> component for linked channels only."""
    if not scene.orbit or len(pinned) == len(scene.shapes):
        return {}
    shapes = scene.shapes
    candidates = [
        s for i, s in enumerate(shapes) if i not in pinned and (s.paths or s.faces)
    ]
    # Isolated anchors retain the authored samples. An isolated path has no
    # other channel to synchronize unless it also owns painted faces.
    if not any(s.faces and s.paths or s.motion_group for s in candidates) and len(
        candidates
    ) == len({bool(s.motion) for s in candidates}):
        return {}
    native = vm.backend3d.ensure(scene.at)
    if native:
        return native.assembly_links(vm, scene, pinned)
    parts = Components(len(shapes))
    scopes, supports, offsets = defaultdict(list), defaultdict(list), defaultdict(list)
    painted, boxes, tracks, motions, parents, ends = set(), {}, {}, {}, {}, {}
    distance = (
        1 if scene.lens.ortho else math.dist(scene.camera.eye, scene.camera.target)
    )
    unit = distance / max(scene.lens.fx, scene.lens.fy)
    for i, s in enumerate(shapes):
        if i in pinned:
            continue
        motion = None
        if s.motion:
            key = id(s.motion)
            if key not in tracks:
                tracks[key] = motions.setdefault(_motion(vm, s), len(motions))
            motion = tracks[key]
        if s.motion_group is not None:
            # An animated parent is an explicit common frame, including
            # articulated parts such as hinges with different local tracks.
            parts.link(i, parents.setdefault(s.motion_group, i))
        if s.oval or not (s.faces or s.paths):
            continue
        vertices = s.vertices
        if s.motion:
            vertices = [apply(s.motion[0], p, s.at) for p in vertices]
        n = len(vertices) + sum(len(f) for f, _ in s.faces) + sum(map(len, s.paths))
        vm.charge(s.at, 3 * n, 640 * n)
        if s.faces:
            painted.add(i)
        width = _width(s) if s.paths else 0
        boxes[i] = _bounds(vertices, (0.5 + width * 0.5) * unit)
        if s.scopes:
            scopes[motion, s.scopes[0]].append(i)
        for strip in [*(f + f[:1] for f, _ in s.faces), *s.paths]:
            for a, b in pairwise(strip):
                edge = _support(vertices[a], vertices[b])
                if edge:
                    line, lo, hi = edge
                    supports[motion, line].append((lo, hi, i))
        if s.paths and not s.faces and len(s.paths) == 1:
            points = [vertices[j] for j in s.paths[0]]
            # Matching local samples in either direction, within the widths
            # of the two strokes, cover offset highlights and outlines.
            if points[-1] < points[0]:
                points.reverse()
            ends[i] = [(p, width * unit * 0.5, i) for p in (points[0], points[-1])]
            signature = tuple(_rounded(sub(p, points[0])) for p in points)
            offsets[motion, signature].append((points[0], width * unit * 0.5, i))

    for spans in supports.values():
        if len(spans) < 2:
            continue
        vm.charge(scene.at, len(spans) * len(spans).bit_length())
        end, owner = -math.inf, spans[0][2]
        for lo, hi, i in sorted(spans):
            if lo < end - 1e-9:
                parts.link(i, owner)
            if hi > end:
                end, owner = hi, i

    for strokes in offsets.values():
        _nearby(vm, scene, parts, strokes)

    for ids in scopes.values():
        _attach(vm, scene, parts, boxes, ids, painted, ends)
    groups = defaultdict(list)
    for i, shape in enumerate(shapes):
        if i not in pinned:
            groups[parts.find(i)].append(i)
    return {
        i: root
        for root, ids in groups.items()
        for i in ids
        if len(ids) > 1 or (not shapes[i].oval and shapes[i].faces and shapes[i].paths)
    }


@dataclass(frozen=True)
class Island:
    paint: str
    index: int


def separate_islands(vm, scene, linked):
    """Keep disconnected flat-painted mesh islands addressable through sampling.

    A single boundary is still required for touching faces, including split
    edges. Restrict splitting to provably disjoint boxes. Decals, object-space
    paint servers, lighting tracks and stroked meshes keep their own grouping.
    """
    if not scene.orbit:
        return scene
    result = copy(scene)
    result.shapes = scene.shapes.copy()
    for i, shape in enumerate(scene.shapes):
        if (
            i in linked
            or shape.kind != "mesh"
            or shape.panel
            or shape.clip_id
            or shape.paths
            or len(shape.faces) < 2
        ):
            continue
        paint = shape.faces[0][1]
        if (
            not isinstance(paint, str)
            or "url(" in paint
            or any(c != paint for _, c in shape.faces)
        ):
            continue
        vm.charge(
            shape.at, len(shape.vertices) + len(shape.faces), 256 * len(shape.faces)
        )
        native = vm.backend3d.ensure(scene.at)
        roots = native.face_islands(vm, shape) if native else _face_islands(vm, shape)
        if roots is not None:
            faces = [
                (face, Island(paint, roots[j]))
                for j, (face, _) in enumerate(shape.faces)
            ]
            result.shapes[i] = replace(shape, faces=faces)
    return result


def _face_islands(vm, shape):
    parts = Components(len(shape.faces))
    seen = {}
    for j, (face, _) in enumerate(shape.faces):
        for v in face:
            parts.link(j, seen.setdefault(shape.vertices[v], j))
    points = defaultdict(list)
    for j, (face, _) in enumerate(shape.faces):
        points[parts.find(j)].extend(shape.vertices[v] for v in face)
    if len(points) < 2:
        return None
    boxes = {j: _bounds(p, 1e-9) for j, p in points.items()}
    active = []
    for j in sorted(boxes, key=lambda k: boxes[k][0][0]):
        vm.charge(shape.at, 1 + len(active))
        active = [k for k in active if boxes[k][0][1] >= boxes[j][0][0]]
        for k in active:
            if _overlap(boxes[k], boxes[j]):
                parts.link(j, k)
        active.append(j)
    if len({parts.find(j) for j in boxes}) < 2:
        return None
    return [parts.find(j) for j in range(len(shape.faces))]
