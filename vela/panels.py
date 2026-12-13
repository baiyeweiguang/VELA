"""Map a reusable SVG subtree onto a depth-tested rectangle in world space.

SVG exposes only affine transforms for ordinary graphics. Parallel projections
need one transform. A perspective pose is a mesh of clipped vector instances
sharing a single source definition, never a bitmap or a script.
"""

from __future__ import annotations

import math
from dataclasses import dataclass, replace

from .geometry import View, apply, dot, invalid, lerp, scalar, vector
from .model import SVG, Attribute, VelaError
from .paths import fmt


@dataclass
class Panel:
    content: list
    box: tuple
    tolerance: float


def collect(vm, sink, env, body, values, style, attrs, at):
    if body is None:
        raise invalid(at, "plane 需要二维 SVG 子块")
    width, height = vector(values[3:], at, 2)
    box = vector(attrs.pop("viewBox", (0.0, 0.0, width, height)), at, 4)
    tol = scalar(attrs.pop("tolerance", 0.75), at)
    if min(width, height, box[2], box[3], tol) <= 0:
        raise invalid(at, "plane 的宽、高、viewBox 尺寸和 tolerance 必须为正")
    if box[0] + box[2] == box[0] or box[1] + box[3] == box[1]:
        raise invalid(at, "plane 的 viewBox 超出浮点精度")
    if style.setdefault("fill", "#fff") == "none":
        raise invalid(at, "plane 是不透明矩形，请为底板指定填色")
    actual = {**sink.actual, "": SVG}
    lexical = {"": SVG, **sink.lexical}
    children = replace(sink.batch(), space=None, canvas=None, actual=actual, lexical=lexical)
    vm.execute(body, env, children)
    return Panel(children.nodes, box, tol)


def clip(vertices, view):
    """Carry source coordinates through clipping *before* perspective division."""
    for normal, offset in view.planes:
        if not vertices:
            return []
        result = []
        p, u = vertices[-1]
        dp = dot(normal, p) + offset
        for q, v in vertices:
            dq = dot(normal, q) + offset
            if dp < 0 < dq or dq < 0 < dp:
                t = dp / (dp - dq)
                result.append((lerp(p, q, t), tuple(a + (b - a) * t for a, b in zip(u, v))))
            if dq >= 0:
                result.append((q, v))
            p, u, dp = q, v, dq
        vertices = result
    return vertices


def num(x):
    return "0" if x == 0 else format(x, ".13g")


def affine(triangle, at):
    """Fit the unique map from three local UV coordinates to canvas XY."""
    (_, (u, v), (x, y)), (_, (u1, v1), (x1, y1)), (_, (u2, v2), (x2, y2)) = triangle
    du, dv, eu, ev = u1 - u, v1 - v, u2 - u, v2 - v
    det = du * ev - dv * eu
    if not det:
        return None
    a = ((x1 - x) * ev - (x2 - x) * dv) / det
    b = ((y1 - y) * ev - (y2 - y) * dv) / det
    c = ((x2 - x) * du - (x1 - x) * eu) / det
    d = ((y2 - y) * du - (y1 - y) * eu) / det
    coeff = (a, b, c, d, x - a * u - c * v, y - b * u - d * v)
    if not all(math.isfinite(q) for q in coeff):
        raise invalid(at, "plane 投影矩阵超出范围")
    return "matrix(" + " ".join(map(num, coeff)) + ")"


def tiles(vm, shape, view, corners):
    at = shape.at
    x, y, w, h = shape.panel.box
    uv = ((x, y), (x + w, y), (x + w, y + h), (x, y + h))
    pairs = list(zip(reversed(corners), uv))
    if view.lens.ortho or all(p[2] == corners[0][2] for p in corners):
        # Orthographic projection remains affine even across the near plane.
        triangle = [
            (p, u, view.project((p[0], p[1], 1.0) if view.lens.ortho else p)[:2])
            for p, u in pairs[:3]
        ]
        matrix = affine(triangle, at)
        if not matrix:
            raise invalid(at, "plane 的 viewBox 超出浮点精度")
        yield matrix, None
        return

    def vertex(p, u):
        return p, u, view.project(p)[:2]

    poly = [vertex(p, u) for p, u in clip(pairs, view)]
    work = [(poly[0], poly[i], poly[i + 1]) for i in range(1, len(poly) - 1)]
    while work:
        vm.charge(at, 12, 512)
        tri = work.pop()
        # The rational interpolant differs from the affine one by
        # sum(wi*wj*(di-dj)*(Pi-Pj))/sum(wi*di). Sum(wi*wj) <= 1/3.
        # Split the worst edge until the bound fits the requested tolerance.
        errors = [
            abs(a[0][2] - b[0][2]) * math.dist(a[2], b[2]) for a, b in zip(tri, tri[1:] + tri[:1])
        ]
        worst = max(errors)
        if worst <= 3 * shape.panel.tolerance * min(v[0][2] for v in tri):
            if matrix := affine(tri, at):
                yield matrix, tuple(v[1] for v in tri)
            continue
        i = errors.index(worst)
        a, b, c = tri[i:] + tri[:i]
        mid = vertex(lerp(a[0], b[0], 0.5), tuple((x + y) * 0.5 for x, y in zip(a[1], b[1])))
        if mid[1] in (a[1], b[1]):
            raise invalid(at, "plane 细分超过浮点精度，请增大 tolerance")
        work.extend(((mid, b, c), (a, mid, c)))


def draw(vm, scene, shape, surface, values, make):
    """Use the kernel's visible surface as the final clip, including holes."""
    at = shape.at
    if not shape.panel.content:
        return [surface] if surface else []
    prefix = f"__vela_plane_{vm.panel_count}_"
    vm.panel_count += 1
    source = prefix + "content"
    defs = [make(vm, shape, "g", {"id": source}, shape.panel.content)]
    if not surface:
        return [make(vm, shape, "defs", {}, defs)]
    base = prefix + "face"
    surface.attributes.append(Attribute("id", base, at))
    vm.reserve(at, len(base) + 6)
    mask = prefix + "clip"
    ref = make(vm, shape, "use", {"href": "#" + base})
    defs.append(make(vm, shape, "clipPath", {"id": mask}, [ref]))
    cache = {}

    def stamp(matrix, uv):
        attrs = {"href": "#" + source, "transform": matrix}
        if uv:
            if uv not in cache:
                name = prefix + str(len(cache))
                cache[uv] = name
                # Slightly overlap the texture samples to cover antialiased
                # internal seams. The outer silhouette is clipped separately.
                cx, cy = (sum(q) / 3 for q in zip(*uv))
                d = (
                    "M"
                    + "L".join(
                        num(x + (x - cx) * 0.15) + " " + num(y + (y - cy) * 0.15) for x, y in uv
                    )
                    + "Z"
                )
                path = make(vm, shape, "path", {"d": d})
                defs.append(make(vm, shape, "clipPath", {"id": name}, [path]))
            # Composite the SVG subtree as one group before antialiasing the
            # tile boundary. The largest float32 below 1 still paints as 255
            # in 8-bit output, avoiding per-child color bleed in Chromium.
            attrs["opacity"] = ".99999994"
            attrs["clip-path"] = "url(#" + cache[uv] + ")"
        return make(vm, shape, "use", attrs)

    # Identical poses share the entire projected artwork. A change to the
    # foreground occluders alone only animates the silhouette clip above.
    poses = {}
    for i, d in enumerate(values):
        if d is None:
            continue
        cam, lens = scene.pose(i)
        m = shape.motion[i] if shape.motion else None
        poses.setdefault((cam, lens, m), []).append(i)
    contents = []
    for (cam, lens, m), steps in poses.items():
        try:
            view = View(cam, lens, scene.viewport)
            points = [view.local(apply(m, p, at) if m else p) for p in shape.vertices]
            parts = [stamp(matrix, uv) for matrix, uv in tiles(vm, shape, view, points)]
            if len(poses) == 1:
                contents.extend(parts)
                continue
            # Emit only the enter/exit boundaries of each discrete pose.
            switches = {0: "none"}
            for i in steps:
                switches[i] = "inline"
                if i < scene.orbit.samples:
                    switches[i + 1] = "none"
            states = []
            for i, mode in switches.items():
                if not states or states[-1][1] != mode:
                    states.append((fmt(i / scene.orbit.samples), mode))
            attrs = {
                "attributeName": "display",
                **scene.orbit.attributes(bool(vm.optimization)),
                "calcMode": "discrete",
                "keyTimes": ";".join(t for t, _ in states),
                "values": ";".join(v for _, v in states),
            }
            trigger = make(vm, shape, "animate", attrs)
            contents.append(make(vm, shape, "g", {"display": states[0][1]}, [trigger, *parts]))
        except VelaError as exc:
            exc.frame = steps[0]
            raise
    if cache:
        # Each triangle instance must be opaque before overlapping its
        # neighbours. Otherwise a translucent child darkens on every seam.
        attrs = dict(zip(("x", "y", "width", "height"), map(num, shape.panel.box)))
        attrs["stroke"] = "none"
        attrs["fill"] = next(a.value for a in surface.attributes if a.name == "fill")
        children = []
        for track in surface.children:
            fields = {a.name: a.value for a in track.attributes}
            if fields.get("attributeName") == "fill":
                children.append(make(vm, shape, "animate", fields))
        backing = make(vm, shape, "rect", attrs, children)
        defs[0].children.insert(0, backing)
    return [
        make(vm, shape, "defs", {}, defs),
        surface,
        make(vm, shape, "g", {"clip-path": "url(#" + mask + ")"}, contents),
    ]
