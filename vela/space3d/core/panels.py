"""Map one reusable SVG subtree onto a depth-tested plane or UV mesh.

SVG exposes only affine transforms for ordinary graphics. Parallel projections
need one transform. A perspective pose is a mesh of clipped vector instances
sharing a single source definition, never a bitmap or a script.
"""

from __future__ import annotations

import math
import re
from dataclasses import dataclass, replace

from ...common.errors import VelaError
from ...svg.model import SVG, Attribute
from .geometry import View, apply, dot, invalid, lerp, scalar, vector


@dataclass
class Panel:
    content: list
    box: tuple
    tolerance: float
    uv: tuple | None = None


def uv_points(vm, data, count, box, at):
    """Freeze normalized vertex UVs in the source artwork's coordinate system."""
    if isinstance(data, str):
        vm.charge(at, len(data), len(data) * 32)
        data = re.split(r"[\s,]+", data.strip())
    if native := vm.backend3d.ensure(at):
        return native.panel_uv(vm, at, data, count, box)
    vm.charge(at, count * 2, count * 160)
    if isinstance(data, list) and data and not isinstance(data[0], list):
        if len(data) != count * 2:
            raise invalid(at, "mesh uv requires one coordinate pair per vertex")
        data = [data[i : i + 2] for i in range(0, len(data), 2)]
    if not isinstance(data, list) or len(data) != count:
        raise invalid(at, "mesh uv requires one coordinate pair per vertex")
    x, y, w, h = box
    result = []
    for i, pair in enumerate(data):
        u, v = vector(pair, at, 2)
        if not (0 <= u <= 1 and 0 <= v <= 1):
            raise invalid(at, f"mesh uv[{i}] coordinates must be in [0,1]")
        result.append((x + w * u, y + h * v))
    return tuple(result)


def triangles(vm, faces, uv, at):
    """Fan-triangulate the fill only. Strokes still use the authored edges."""
    if native := vm.backend3d.ensure(at):
        yield from native.panel_triangles(vm, at, faces, uv)
        return
    for face in faces:
        for i in range(1, len(face) - 1):
            vm.charge(at, 3, 224)
            tri = (face[0], face[i], face[i + 1])
            (x, y), (a, b), (c, d) = (uv[j] for j in tri)
            if (a - x) * (d - y) == (b - y) * (c - x):
                raise invalid(at, f"mesh uv triangle {tri} is degenerate. Check the coordinates and viewBox")
            yield tri


def collect(vm, sink, env, body, values, style, attrs, at, vertex_count=None):
    if body is None:
        raise invalid(at, "plane requires a 2D SVG child block")
    kind = "plane" if vertex_count is None else "mesh"
    width, height = vector(values[3:], at, 2) if kind == "plane" else (1.0, 1.0)
    box = vector(attrs.pop("viewBox", (0.0, 0.0, width, height)), at, 4)
    tol = scalar(attrs.pop("tolerance", 0.75), at)
    if min(width, height, box[2], box[3], tol) <= 0:
        raise invalid(at, f"{kind} width, height, viewBox dimensions and tolerance must be positive")
    if box[0] + box[2] == box[0] or box[1] + box[3] == box[1]:
        raise invalid(at, f"{kind} viewBox exceeds floating-point precision")
    if style.setdefault("fill", "#fff") == "none":
        raise invalid(at, f"A {kind} texture requires an opaque background")
    uv = uv_points(vm, attrs.pop("uv"), vertex_count, box, at) if kind == "mesh" else None
    actual = {**sink.actual, "": SVG}
    lexical = {"": SVG, **sink.lexical}
    # Texture nodes are private to the panel. Sounds belong to the enclosing
    # scene batch, including when a return or break exits the drawing early.
    children = replace(sink, nodes=[], visible=False, space=None, canvas=None,
                       parent=None, actual=actual, lexical=lexical)
    spatial, transform = vm.spatial_context, vm.transform_context
    vm.spatial_context = vm.transform_context = None
    try:
        vm.execute(body, env, children)
    finally:
        vm.spatial_context, vm.transform_context = spatial, transform
    return Panel(children.nodes, box, tol, uv)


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
        raise invalid(at, "Texture projection matrix is out of range")
    return matrix_text(coeff)


def matrix_text(coeff):
    return "matrix(" + " ".join(map(num, coeff)) + ")"


def tiles(vm, shape, view, pairs):
    at = shape.at
    if view.lens.ortho or all(p[2] == pairs[0][0][2] for p, _ in pairs):
        # Orthographic projection remains affine even across the near plane.
        triangle = [
            (p, u, view.project((p[0], p[1], 1.0) if view.lens.ortho else p)[:2])
            for p, u in pairs[:3]
        ]
        matrix = affine(triangle, at)
        if not matrix:
            raise invalid(at, "Texture viewBox exceeds floating-point precision")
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
            raise invalid(at, "Texture subdivision exceeds floating-point precision. Increase tolerance")
        work.extend(((mid, b, c), (a, mid, c)))


def draw(vm, scene, shape, surfaces, make):
    """Share the artwork across faces and retain it even when fully hidden."""
    if not shape.panel.content:
        return [node for _, node, _ in surfaces]
    prefix = f"__vela_plane_{vm.panel_count}_"
    vm.panel_count += 1
    source = prefix + "content"
    defs = [make(vm, shape, "g", {"id": source}, shape.panel.content)]
    if shape.panel.uv:
        vm.charge(shape.at, len(shape.faces), len(shape.faces) * 96)
        faces = {paint: indices for indices, paint in shape.faces}
    parts = []
    for i, (paint, surface, values) in enumerate(surfaces):
        if shape.panel.uv:
            indices = faces[paint]
            uv = tuple(shape.panel.uv[j] for j in indices)
            name = f"{prefix}{i}_"
        else:
            indices = (3, 2, 1, 0)
            x, y, w, h = shape.panel.box
            uv = ((x, y), (x + w, y), (x + w, y + h), (x, y + h))
            name = prefix
        corners = [(shape.vertices[j], coord) for j, coord in zip(indices, uv)]
        parts.extend(
            project_face(vm, scene, shape, surface, values, make, name, defs, source, corners)
        )
    return [make(vm, shape, "defs", {}, defs), *parts]


def project_face(vm, scene, shape, surface, values, make, prefix, defs, source, corners):
    """Use the kernel's visible surface as the final clip, including holes."""
    at = shape.at
    base = prefix + "face"
    surface.attributes.append(Attribute("id", base, at))
    vm.reserve(at, len(base) + 6)
    mask = prefix + "clip"
    ref = make(vm, shape, "use", {"href": "#" + base})
    if shape.panel.uv and len(shape.faces) > 1:
        # Two independent antialiased clips leave a hairline of background
        # along their common edge. Sample the same binary coverage for both
        # the visible fill and the decal, independent of the lit fill colour.
        surface.attributes.append(Attribute("shape-rendering", "crispEdges", at))
        vm.reserve(at, len(' shape-rendering="crispEdges"'))
        defs.append(make(vm, shape, "mask", {"id": mask, "mask-type": "alpha"}, [ref]))
        crop = "mask"
    else:
        defs.append(make(vm, shape, "clipPath", {"id": mask}, [ref]))
        crop = "clip-path"
    cache = {}

    def stamp(matrix, uv):
        target = prefix + "backed" if uv and shape.panel.uv else source
        attrs = {"href": "#" + target, "transform": matrix}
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
    if not poses:
        # A stationary patch can first be revealed by a moving occluder
        # between authored samples. Its visible clip carries that event.
        poses[(*scene.pose(0), None)] = [0]
    contents = []
    native = vm.backend3d.ensure(at)
    for (cam, lens, m), steps in poses.items():
        try:
            if native:
                samples = native.panel_tiles(
                    vm, at, cam, lens, scene.viewport, m, corners, shape.panel.tolerance
                )
                parts = [stamp(matrix_text(coeff), part) for coeff, part in samples]
            else:
                view = View(cam, lens, scene.viewport)
                pairs = [(view.local(apply(m, p, at) if m else p), uv) for p, uv in corners]
                parts = [stamp(matrix, part) for matrix, part in tiles(vm, shape, view, pairs)]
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
                    states.append((scene.orbit.stamp(i), mode))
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
        if shape.panel.uv:
            # Different face normals can give different backing colors.
            art = make(vm, shape, "use", {"href": "#" + source})
            defs.append(make(vm, shape, "g", {"id": prefix + "backed"}, [backing, art]))
        else:
            defs[0].children.insert(0, backing)
    return [
        surface,
        make(vm, shape, "g", {crop: "url(#" + mask + ")"}, contents),
    ]
