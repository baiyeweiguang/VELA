"""Extrude disjoint or nested simple contours using the even-odd fill rule."""

from itertools import chain

from .geometry import _integer_column
from .model import Attribute
from .path_metrics import Path2D
from .std3d_common import arity, error, point, positive, reserve
from .svg_checks import path_commands


def _svg_rings(vm, profile, at):
    path = profile if isinstance(profile, Path2D) else Path2D(vm, profile, at)
    d = path.source
    vm.charge(at, len(d) + len(path._pieces))
    count = 0
    opened = False
    for cmd, _, _ in path_commands(d, Attribute("d", d, at)):
        if (cmd == "M" and opened) or (cmd != "M" and not opened):
            raise error(at, "extrude 的每条 SVG 子路径须以 M 开头，以 Z 闭合")
        if cmd == "Z":
            count += 1
        opened = cmd != "Z"
    if opened or not count:
        raise error(at, "extrude 需要以 Z 闭合的 SVG 轮廓")

    # Arc-length integration subdivides curves non-uniformly. Visit each
    # original segment once and keep its exact endpoints, including corners.
    ring = []
    previous = None
    for start, end, curve, _, _, high, _ in path._pieces:
        if high != 1:
            continue
        if start != previous:
            if ring:
                yield ring
            ring = []
            count -= 1
        samples = 16 if curve else 1
        vm.capacity(len(ring) + samples, at, samples)
        vm.charge(at, 8 * samples, 128 * samples)
        for i in range(samples):
            p = curve(i / samples) if i else start
            ring.append([p.real, -p.imag])
        previous = end
    if count:
        raise error(at, "extrude 子路径退化或轮廓相接")
    yield ring


def _profiles(vm, profile, at):
    if isinstance(profile, (str, Path2D)):
        return _svg_rings(vm, profile, at)
    if not isinstance(profile, list) or not profile:
        raise error(at, "extrude 需要非空点列、轮廓数组或闭合 SVG 路径")
    first = profile[0]
    nested = isinstance(first, list) and first and isinstance(first[0], list)
    return profile if nested else [profile]


def _pairs(ring):
    for i, b in enumerate(ring):
        yield ring[i - 1], b


def _turn(a, b, c):
    return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])


def _intersect(a, b, c, d):
    for i in (0, 1):
        if max(a[i], b[i]) < min(c[i], d[i]) or max(c[i], d[i]) < min(a[i], b[i]):
            return False
    return _turn(a, b, c) * _turn(a, b, d) <= 0 and _turn(c, d, a) * _turn(c, d, b) <= 0


def _inside(p, ring):
    return (
        sum(
            (_turn(a, b, p) > 0) == (b[1] > a[1])
            for a, b in _pairs(ring)
            if (a[1] > p[1]) != (b[1] > p[1])
        )
        % 2
    )


def _contours(vm, profile, at):
    xy, sizes = [], []
    for raw in _profiles(vm, profile, at):
        if not isinstance(raw, list) or len(raw) < 3:
            raise error(at, "extrude 每个轮廓至少需要三个点")
        # Repeated references to a long input array can expand to a very
        # large polygon. Check the total edge count before copying a ring.
        vm.capacity(3 * (len(xy) + len(raw) - 1), at, 0)
        vm.charge(at, len(raw), 160 * len(raw))
        ring = [point(p, at, 2) for p in raw]
        if ring[-1] == ring[0]:
            ring.pop()
        if len(ring) < 3:
            raise error(at, "extrude 每个轮廓至少需要三个不同的点")
        # Precharge the quadratic simplicity and nesting tests by ring.
        vm.charge(at, 4 * len(ring) * (2 * len(xy) + len(ring)), 1024 * len(ring))
        sizes.append(len(ring))
        xy.extend(ring)

    n = len(xy)
    # Exact binary64 orientation signs, including translated or collinear
    # contours. The third entry is the original index in the mesh.
    coords = iter(_integer_column(chain.from_iterable(xy)))
    vertices = [(next(coords), next(coords), i) for i in range(n)]
    if len({(x, y) for x, y, _ in vertices}) != n:
        raise error(at, "extrude 轮廓顶点重复或相接")

    start, rings = 0, []
    for size in sizes:
        ring = vertices[start : start + size]
        for i, b in enumerate(ring):
            a, c = ring[i - 1], ring[(i + 1) % size]
            if not _turn(a, b, c) and not (min(a, c) < b < max(a, c)):
                raise error(at, "extrude 轮廓含折返或重叠边")
        rings.append(ring)
        start += size
    segments = [edge for ring in rings for edge in _pairs(ring)]
    for i, (a, b) in enumerate(segments):
        vm.charge(at)
        for j in range(i):
            c, d = segments[j]
            if c not in (a, b) and d not in (a, b) and _intersect(a, b, c, d):
                raise error(at, "extrude 不支持自交、相交或相切轮廓")

    depths = [sum(_inside(r[0], s) for s in rings if r is not s) for r in rings]
    for ring, depth in zip(rings, depths):
        area = sum(_turn(ring[0], a, b) for a, b in _pairs(ring))
        if (area > 0) != (depth % 2 == 0):
            ring.reverse()
    return xy, rings, depths


def _bridge(vm, at, shell, hole):
    """Splice a hole into the boundary using two copies of a visible chord."""
    h = max(hole)
    vm.charge(at, len(shell) * len(shell).bit_length(), 256 * len(shell))
    candidates = sorted(
        (i for i, b in enumerate(shell) if b[0] > h[0]),
        key=lambda i: (shell[i][0] - h[0]) ** 2 + (shell[i][1] - h[1]) ** 2,
    )
    for i in candidates:
        a, b, c = shell[i - 1], shell[i], shell[(i + 1) % len(shell)]
        # At a previous bridge several wedges may share this vertex.
        left, right = _turn(a, b, h) > 0, _turn(b, c, h) > 0
        if not ((left and right) if _turn(a, b, c) > 0 else (left or right)):
            continue
        vm.charge(at, 4 * len(shell))
        if any(_intersect(h, b, u, v) for u, v in _pairs(shell) if b not in (u, v)):
            continue
        j = hole.index(h)
        return shell[: i + 1] + hole[j:] + hole[: j + 1] + shell[i:]
    raise error(at, "extrude 无法连接内孔与边界")


def _caps(vm, at, ring):
    """Keep convex caps intact. Triangulate concave or bridged contours."""
    if all(_turn(ring[i - 2], ring[i - 1], c) >= 0 for i, c in enumerate(ring)):
        yield ring
        return
    work = ring.copy()
    while len(work) >= 3:
        for i, b in enumerate(work):
            a, c = work[i - 1], work[(i + 1) % len(work)]
            if _turn(a, b, c) <= 0:
                continue
            vm.charge(at, 4 * len(work))
            if any(
                _turn(a, b, p) >= 0 and _turn(b, c, p) >= 0 and _turn(c, a, p) >= 0
                for p in work
                if p not in (a, b, c)
            ):
                continue
            yield a, b, c
            work.pop(i)
            break
        else:
            raise error(at, "extrude 无法三角化轮廓")


def extrude(vm, args, at):
    arity(args, at, "extrude", 2)
    depth = positive(args[1], at)
    xy, rings, depths = _contours(vm, args[0], at)
    n = len(xy)
    vm.capacity(3 * n, at, 3 * n)
    vm.charge(at, 3 * n, 384 * n)
    caps = []
    for shell, level in zip(rings, depths):
        if level % 2:
            continue
        holes = [
            r for r, d in zip(rings, depths) if d == level + 1 and _inside(r[0], shell)
        ]
        # Right-to-left processing leaves all unbridged holes to the left
        # of the chord joining this hole's rightmost vertex to the shell.
        for hole in sorted(holes, key=max, reverse=True):
            shell = _bridge(vm, at, shell, hole)
        caps.extend(_caps(vm, at, shell))

    reserve(vm, at, 2 * n, n + 2 * len(caps))
    vertices = [[x, y, z] for z in (0.0, depth) for x, y in xy]
    faces, edges = [], []
    for cap in caps:
        faces.append([float(p[2]) for p in reversed(cap)])
        faces.append([float(p[2] + n) for p in cap])
    for ring in rings:
        for a, b in _pairs(ring):
            i, j = float(a[2]), float(b[2])
            faces.append([i, j, j + n, i + n])
            edges.extend([[i, j], [i + n, j + n], [i, i + n]])
    return {"vertices": vertices, "faces": faces, "edges": edges}
