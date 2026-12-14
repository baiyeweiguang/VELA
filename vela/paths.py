"""Compact visible 3D outlines without bridging gaps or moving cut endpoints."""

from collections import defaultdict, deque
from itertools import pairwise


def fmt(x, digits=6):
    text = f"{x:.{digits}f}"
    if digits:
        text = text.rstrip("0").rstrip(".")
    return "0" if text == "-0" else text


def xy(p, digits):
    return fmt(p[0], digits) + " " + fmt(p[1], digits)


def between(a, b, c):
    """Only forward, straight runs. Never erase a turn back along the same line."""
    x, y = b[0] - a[0], b[1] - a[1]
    u, v = c[0] - b[0], c[1] - b[1]
    return x * u + y * v >= 0 and abs(x * v - y * u) <= 1e-10 * max(
        abs(x), abs(y), abs(u), abs(v)
    )


def simplify(points, closed=False):
    out = deque()
    for p in points:
        if out and out[-1] == p:
            continue
        while len(out) >= 2 and between(out[-2], out[-1], p):
            out.pop()
        out.append(p)
    if closed:
        while len(out) >= 3:
            if out[-1] == out[0] or between(out[-2], out[-1], out[0]):
                out.pop()
            elif between(out[-1], out[0], out[1]):
                out.popleft()
            else:
                break
    return out


def compact(points, digits, closed=False):
    # Collinearity can be lost by rounding, and rounding can collapse vertices.
    # Perform both passes after clipping, never on the visibility geometry.
    points = simplify(points, closed)
    return simplify(((round(x, digits), round(y, digits)) for x, y in points), closed)


def mesh_runs(edges, bends):
    """Walk each undirected edge once, starting with odd degree vertices.

    Only an original vertex index connects edges. Two clipping cuts with
    coincident screen coordinates always get different terminal nodes.
    """
    graph = defaultdict(list)
    positions = {}
    for k, (i, a, j, b) in enumerate(edges):
        if i is None:
            i = -2 * k - 1
        if j is None:
            j = -2 * k - 2
        if not bends:
            # Butt/square caps only allow straight continuations. Separate
            # crossing lines at a grid vertex and verify the turn below.
            x, y = b[0] - a[0], b[1] - a[1]
            axis = abs(x) < abs(y)
            slope = round(x / y if axis else y / x, 10)
            i, j = (i, axis, slope), (j, axis, slope)
        positions[i], positions[j] = a, b
        graph[i].append((k, j))
        graph[j].append((k, i))
    used = set()
    odd = [i for i, adj in graph.items() if len(adj) % 2]
    for starts in (odd, graph):
        for start in starts:
            neighbors = graph[start]
            while neighbors:
                p = start
                path = [positions[p]]
                while graph[p]:
                    k, q = graph[p][-1]
                    if k in used:
                        graph[p].pop()
                        continue
                    if (
                        not bends
                        and len(path) > 1
                        and not between(path[-2], path[-1], positions[q])
                    ):
                        break
                    graph[p].pop()
                    used.add(k)
                    path.append(positions[q])
                    p = q
                if len(path) > 1:
                    yield path


def visible(shape, strip, vertices, view, vis, trace):
    for i, j in pairwise(strip):
        vis.charge(shape.at, 1, 96)
        edge = view.segment(vertices[i], vertices[j])
        if edge:
            for a, b, left, right in vis.edge(*edge, shape.at, trace is not None):
                # Shared face planes can cut their own endpoint by a few ulps.
                start = (
                    i if coincident(a, edge[0]) and view.contains(vertices[i]) else None
                )
                end = (
                    j if coincident(b, edge[1]) and view.contains(vertices[j]) else None
                )
                if trace is not None and max(abs(a[0] - b[0]), abs(a[1] - b[1])) > 1e-7:
                    vis.charge(shape.at, 1, 128)
                    trace.append(
                        (
                            i,
                            j,
                            -1 if start is not None else left,
                            -1 if end is not None else right,
                        )
                    )
                yield (
                    start,
                    (edge[0] if start is not None else a)[:2],
                    end,
                    (edge[1] if end is not None else b)[:2],
                )


def coincident(a, b):
    return abs(a[0] - b[0]) <= 1e-10 and abs(a[1] - b[1]) <= 1e-10


def strips(shape, vertices, view, vis, join, trace):
    if join:
        edges = []
        for strip in shape.paths:
            for i, a, j, b in visible(shape, strip, vertices, view, vis, trace):
                if not coincident(a, b):
                    vis.charge(shape.at, 2, 640)
                    edges.append((i, a, j, b))
        yield from mesh_runs(edges, shape.style.get("stroke-linecap") == "round")
        return
    for strip in shape.paths:
        path = []
        last = None
        for i, a, j, b in visible(shape, strip, vertices, view, vis, trace):
            if not path or i is None or i != last:
                if path:
                    yield path
                path = [a]
            path.append(b)
            last = j
        if path:
            yield path


def outlines(shape, vertices, view, vis, digits, interpolate, trace=None):
    """Stable point order is required when SMIL interpolates between samples."""
    join = shape.kind == "mesh" and shape.simple_stroke and not interpolate
    parts = []
    single = None
    for path in strips(shape, vertices, view, vis, join, trace):
        if not interpolate:
            path = compact(path, digits)
        if len(path) < 2:
            continue
        coords = [xy(p, digits) for p in path]
        if interpolate:
            coords = [s for i, s in enumerate(coords) if not i or s != coords[i - 1]]
            if len(coords) < 2:
                continue
        if shape.kind == "line" and len(coords) == 2 and not parts:
            single = tuple(coords)
        parts.append("M" + "L".join(coords))
    if single and len(parts) == 1:
        return single
    return "".join(parts)
