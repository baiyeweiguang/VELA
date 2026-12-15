"""Profile and sampled surfaces for std:3d. All grid connectivity is index based."""

from __future__ import annotations

import math

from .geometry import X, Y, Z, add, cross, dot, mul, sub
from .rotation import sincos
from .std3d_common import (
    arity,
    error,
    number,
    point,
    positive,
    reserve,
    segments,
    unit,
)
from .std3d_primitives import option, revolve


def _points(vm, values, dim, at):
    if not isinstance(values, list) or len(values) < 2:
        raise error(at, f"需要至少两个 {dim} 维点")
    vm.charge(at, 4 * len(values), 128 * len(values))
    return [point(p, at, dim) for p in values]


def _closed(points, at):
    if points[0] != points[-1]:
        return False
    points.pop()
    if len(points) < 3 or all(p == points[0] or p == points[1] for p in points):
        raise error(at, "闭合轮廓或路径至少需要三个点")
    return True


def lathe(vm, args, at):
    arity(args, at, "lathe", 1, 2)
    n = segments(option(args, 1, 32.0), at)
    if isinstance(args[0], list) and len(args[0]) > 1:
        # Repeating the first point still creates len(profile)-1 strips.
        vm.capacity(n * (len(args[0]) - 1), at, 0)
    profile = _points(vm, args[0], 2, at)
    closed = _closed(profile, at)
    for i, (r, y) in enumerate(profile):
        if r < 0:
            raise error(at, "lathe 半径不能为负")
        if i or closed:
            prev = profile[i - 1]
            if (r == prev[0] and y == prev[1]) or r == prev[0] == 0:
                raise error(at, "lathe 相邻截面点不能重合或同时在旋转轴上")
    return revolve(vm, at, profile, n, closed=closed)


def _diagonal(a, b, c, d, at):
    """Keep planar convex cells. For other cells select a consistent diagonal."""
    ab, ac, ad = sub(b, a), sub(c, a), sub(d, a)
    bc, bd, cd = sub(c, b), sub(d, b), sub(d, c)
    lengths = (dot(ab, ab), dot(bc, bc), dot(cd, cd), dot(ad, ad))
    if min(lengths) < 1e-30:
        raise error(at, "曲面相邻顶点重合")
    # Opposite triangle normals align on the interior diagonal of a concave
    # cell. On a twisted cell prefer the pair with the larger dot product.
    abc, acd = cross(ab, ac), cross(ac, ad)
    abd, bcd = cross(ab, ad), cross(bc, bd)
    along_ac, along_bd = dot(abc, acd), dot(abd, bcd)
    area2 = max(dot(n, n) for n in (abc, acd, abd, bcd))
    if area2 < 1e-60:
        raise error(at, "曲面网格单元退化")
    if dot(abc, ad) ** 2 <= 1e-20 * area2 * max(lengths):
        if min(along_ac, along_bd) > 0:
            return None
        if max(along_ac, along_bd) <= 0:
            raise error(at, "曲面网格单元自交或退化")
    return along_ac >= along_bd


def _grid(vm, at, vertices, cols, rows, *, wrap_u=True, wrap_v=False, flip=False):
    """Join adjacent samples without exposing triangulation edges to SVG."""
    nu, nv = cols - int(not wrap_u), rows - int(not wrap_v)
    ids = [float(i) for i in range(len(vertices))]
    faces = []
    count = nu * nv  # reserve() already accounted for one face per cell.
    for j in range(nv):
        vm.charge(at)
        bottom, top = j * cols, (j + 1) % rows * cols
        for i in range(nu):
            k = (i + 1) % cols
            a, b, c, d = bottom + i, bottom + k, top + k, top + i
            if flip:
                b, d = d, b
            ac = _diagonal(vertices[a], vertices[b], vertices[c], vertices[d], at)
            if ac is None:
                faces.append([ids[a], ids[b], ids[c], ids[d]])
                continue
            count += 1
            vm.capacity(count, at, 0)
            vm.charge(at, 6, 256)
            if not ac:
                a, b, c, d = b, c, d, a
            faces.append([ids[a], ids[b], ids[c]])
            faces.append([ids[a], ids[c], ids[d]])
    result = {"vertices": vertices, "faces": faces}
    if count > nu * nv:
        n = nu * rows + nv * cols
        vm.capacity(n, at, 0)
        vm.charge(at, 3 * n, 160 * n)
        edges = []
        for j in range(rows):
            for i in range(cols):
                start = ids[j * cols + i]
                if i < nu:
                    edges.append([start, ids[j * cols + (i + 1) % cols]])
                if j < nv:
                    edges.append([start, ids[(j + 1) % rows * cols + i]])
        result["edges"] = edges
    return result


def loft(vm, args, at):
    arity(args, at, "loft", 1)
    rings = args[0]
    if not isinstance(rings, list) or len(rings) < 2 or not isinstance(rings[0], list):
        raise error(at, "loft 至少需要两个截面环")
    n = len(rings[0])
    vm.charge(at, len(rings))
    if n < 3 or any(not isinstance(r, list) or len(r) != n for r in rings):
        raise error(at, "loft 每环顶点数须相同且至少为三个")
    reserve(vm, at, n * len(rings), n * (len(rings) - 1))
    vertices = [point(p, at) for ring in rings for p in ring]
    return _grid(vm, at, vertices, n, len(rings), flip=True)


def surface(vm, args, at):
    arity(args, at, "surface", 3, 4)
    vm.require_callback(args[0], at)
    opts = option(args, 3, {})
    if (
        not isinstance(opts, dict)
        or len(opts) > 2
        or any(
            k not in ("closedU", "closedV") or not isinstance(v, bool) for k, v in opts.items()
        )
    ):
        raise error(at, "surface 选项仅支持布尔值 closedU、closedV")
    u, v = opts.get("closedU", False), opts.get("closedV", False)
    nu, nv = segments(args[1], at, 3 if u else 1), segments(args[2], at, 3 if v else 1)
    cols, rows = nu + int(not u), nv + int(not v)
    reserve(vm, at, cols * rows, nu * nv)
    call = vm.bind_callback(args[0], at, cols * rows)
    vertices = [point(call([i / nu, j / nv]), at) for j in range(rows) for i in range(cols)]
    return _grid(vm, at, vertices, cols, rows, wrap_u=u, wrap_v=v)


def _transport(x, a, b, at):
    # Shortest rotation from unit tangent a to b applied to x perpendicular to a.
    denom = 1 + dot(a, b)
    if denom < 1e-12:
        raise error(at, "sweep 相邻路径方向不能相反")
    x = sub(x, mul(add(a, b), dot(x, b) / denom))
    return unit(cross(b, cross(x, b)), at)


def _frames(path, closed, at):
    """Parallel-transport frames with closed-loop residual twist spread by length."""
    n = len(path)
    parts = [sub(path[(i + 1) % n], p) for i, p in enumerate(path) if i + 1 < n or closed]
    lengths = [math.hypot(*p) for p in parts]
    if min(lengths) < 1e-15:
        raise error(at, "sweep 路径相邻顶点不能重合")
    dirs = [mul(p, 1 / length) for p, length in zip(parts, lengths)]
    tangents = []
    for i in range(n):
        if not closed and i in (0, n - 1):
            tangents.append(dirs[0 if i == 0 else -1])
        else:
            tangent = add(dirs[i - 1], dirs[i])
            if math.hypot(*tangent) < 1e-12:
                raise error(at, "sweep 路径不能原路折返")
            tangents.append(unit(tangent, at))
    t = tangents[0]
    axis = min((X, Y, Z), key=lambda a: abs(dot(a, t)))
    axes = [unit(cross(t, cross(axis, t)), at)]
    for i in range(1, n):
        axes.append(_transport(axes[-1], tangents[i - 1], tangents[i], at))
    twist = 0.0
    if closed:
        end = _transport(axes[-1], tangents[-1], t, at)
        twist = math.atan2(dot(t, cross(end, axes[0])), dot(end, axes[0])) / math.fsum(lengths)
    distance = 0.0
    for i, (t, x) in enumerate(zip(tangents, axes)):
        if i:
            distance += lengths[i - 1]
        if twist:
            s, c = sincos(twist * distance)
            x = add(mul(x, c), mul(cross(t, x), s))
        yield x, cross(t, x)


def sweep(vm, args, at):
    arity(args, at, "sweep", 2, 3)
    path = _points(vm, args[1], 3, at)
    closed = _closed(path, at)
    flip = False
    if isinstance(args[0], list):
        if len(args) != 2:
            raise error(at, "sweep 仅使用圆管半径时可以指定分段数")
        profile = _points(vm, args[0], 2, at)
        _closed(profile, at)
        x0, y0 = profile[0]
        area = math.fsum(
            (y - y0) * (profile[i - 1][0] - x0) - (x - x0) * (profile[i - 1][1] - y0)
            for i, (x, y) in enumerate(profile)
        )
        if len(profile) < 3 or not area:
            raise error(at, "sweep 截面需要至少三个点且面积非零")
        flip = area < 0
        n = len(profile)
    else:
        radius = positive(args[0], at)
        n = segments(option(args, 2, 16.0), at)
        vm.charge(at, 4 * n, 128 * n)
        profile = [
            (radius * c, radius * s) for s, c in (sincos(math.tau * i / n) for i in range(n))
        ]
    reserve(vm, at, n * len(path), n * (len(path) - int(not closed)))
    vm.charge(at, 32 * len(path), 640 * len(path))
    vertices = []
    for p, (x, y) in zip(path, _frames(path, closed, at)):
        for u, v in profile:
            q = add(p, add(mul(x, u), mul(y, v)))
            vertices.append([number(value, at) for value in q])
    return _grid(vm, at, vertices, n, len(path), wrap_v=closed, flip=flip)
