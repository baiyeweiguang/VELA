"""Lower a collected scene to SVG. No generated script or runtime 3D dependency."""

from __future__ import annotations

import math
import re
from collections import defaultdict
from copy import copy
from dataclasses import dataclass, field, replace
from itertools import pairwise

from ...common.errors import VelaError
from ...svg.model import SVG, Attribute, Element, Literal
from ...svg.path_encoding import fmt
from ...svg.serializer import ATTRIBUTE, TEXT
from ...svg.tracks import optimize_track, static_path
from .assemblies import Island, assemblies, separate_islands
from .conics import FULL, Ellipse, project
from .geometry import View, apply, invalid, linear
from .motion import ColorTrack
from .occlusion import Face, Tree, Visibility, bounds
from .paths import compact, outlines, xy
from .refinement import Frame, Schedule, expand, pinned_shapes, refine, signature
from .scene import Shape
from .visible_clip import visible_clip


def boundary(vm, pieces, at):
    """Cancel shared edges before rasterization, including one-to-many T junctions.

    Sweep each supporting line in screen space. Opposite directed segments
    cancel by winding, and surviving edges form closed outer and hole loops.
    Keep vertex identity independent of the final output precision.
    """
    supports = defaultdict(dict)
    for piece in pieces:
        vm.charge(at, len(piece), 256 * len(piece))
        for a, b in zip(piece, piece[1:] + piece[:1]):
            p, q = (round(a[0], 6), round(a[1], 6)), (round(b[0], 6), round(b[1], 6))
            if p == q:
                continue
            i = int(abs(a[0] - b[0]) < abs(a[1] - b[1]))
            j = 1 - i
            slope = (b[j] - a[j]) / (b[i] - a[i])
            line = i, round(slope, 9), round(a[j] - slope * a[i], 7)
            events = supports[line]
            events[p] = events.get(p, 0) + 1
            events[q] = events.get(q, 0) - 1
    outgoing = defaultdict(list)
    for (axis, _, _), events in supports.items():
        winding = 0
        points = sorted((p for p, n in events.items() if n), key=lambda p: (p[axis], p[1 - axis]))
        for p, q in pairwise(points):
            winding += events[p]
            if winding:
                a, b = (p, q) if winding > 0 else (q, p)
                vm.charge(at, abs(winding))
                outgoing[a].extend([b] * abs(winding))
    for start in list(outgoing):
        if start not in outgoing:
            continue
        p = start
        loop = [p]
        while True:
            dest = outgoing[p].pop()
            if not outgoing[p]:
                del outgoing[p]
            if dest == start and start not in outgoing:
                break
            loop.append(dest)
            p = dest
        loop = compact(loop, vm.projection_digits, closed=True)
        if len(loop) >= 3:
            yield "M" + "L".join(xy(p, vm.projection_digits) for p in loop) + "Z"


@dataclass
class Item:
    shape: Shape
    vertices: list
    oval: Ellipse | None
    clipped: list
    faces: list = field(default_factory=list)
    box: tuple = ()


def project_items(vm, scene, view):
    def local_vertices(shape):
        vertices = shape.samples(vm)
        vm.charge(shape.at, len(vertices), len(vertices) * 120)
        return [view.local(p) for p in vertices]

    items = []
    for shape in scene.shapes:
        vm.charge(shape.at, 1, 256)
        oval = None
        if shape.oval and shape.simple_stroke:
            oval = project(view, shape.oval, vm.projection_digits)
        clipped = oval.clipped(view) if oval else []
        if clipped and shape.faces:
            oval = None
        vertices = [] if oval else local_vertices(shape)
        items.append(Item(shape, vertices, oval, clipped))

    # An isolated disk can be drawn directly. Where it can influence
    # another primitive's visibility, keep the same polygon for both
    # drawing and occlusion. Overestimating a box is safe here.
    disks = [item for item in items if item.oval and item.shape.faces]
    if disks and len(items) > 1:
        vm.charge(scene.at, len(items) * len(items).bit_length(), len(items) * 192)
        for item in items:
            if item.oval:
                item.box = item.oval.box
            elif all(p[2] >= view.camera.near for p in item.vertices):
                item.box = bounds([view.project(p) for p in item.vertices])
            else:
                item.box = (-math.inf, -math.inf, math.inf, math.inf)
        tree = Tree(items)
        for item in disks:
            if any(other is not item for other in tree.query(item.box)):
                item.oval = None
                item.vertices = local_vertices(item.shape)
    return items


def curve_output(vm, item, vis, orbit):
    shape, oval = item.shape, item.oval
    arcs = FULL if shape.faces else oval.visible(item.clipped, vis, shape.at)
    if not arcs:
        return None
    # A rotated SVG element rotates a paint server too. Use A commands
    # for paint servers, partial visibility and all SMIL path tracks.
    if (
        not orbit
        and arcs == FULL
        and not any("url(" in shape.style.get(k, "") for k in ("fill", "stroke"))
    ):
        return oval.attributes(shape.kind, vm.projection_digits)
    vm.charge(shape.at, len(arcs), len(arcs) * 320)
    return vm.string(oval.path(arcs, vm.projection_digits), shape.at)


def frame(vm, scene, camera):
    view = View(camera, scene.lens, scene.viewport)
    faces = []
    items = project_items(vm, scene, view)
    continuous = True
    source = 0
    for item in items:
        shape = item.shape
        at = shape.at
        if shape.faces or item.clipped or not all(view.contains(p) for p in item.vertices):
            continuous = False
        if item.oval:
            source += len(shape.faces)
            continue
        for indices, color in shape.faces:
            vm.charge(at, len(indices), 256 + len(indices) * 192)
            points = view.polygon([item.vertices[i] for i in indices])
            face = Face.create(points, len(faces), color)
            if face:
                face.source = source
                faces.append(face)
                item.faces.append(face)
            source += 1
    vis = Visibility(faces, vm.charge, scene.at)
    output = Frame()
    for index, item in enumerate(items):
        shape, vertices, projected = item.shape, item.vertices, item.faces
        at = shape.at
        if item.oval:
            curve = curve_output(vm, item, vis, scene.orbit)
            if curve:
                if shape.faces:
                    output[index, "surface", shape.faces[0][1]] = curve
                if shape.paths:
                    output[index, "stroke", ""] = curve
            continue
        if shape.kind in ("point", "text"):
            p = vertices[0]
            if view.contains(p):
                q = view.project(p)
                if vis.visible(q, at):
                    output[index, "anchor", ""] = (
                        fmt(q[0], vm.projection_digits),
                        fmt(q[1], vm.projection_digits),
                    )
            continue
        fills = defaultdict(list)
        traces = defaultdict(list)
        for f in projected:
            if f.color is not None:
                trace = traces[f.color] if scene.orbit else None
                fills[f.color].extend(vis.surface(f, at, trace))
        for color, pieces in fills.items():
            path = vm.build_string(boundary(vm, pieces, at), at)
            if path:
                output[index, "surface", color] = path
                if scene.orbit and traces[color]:
                    output.sources[index, "surface", color] = traces[color]
        if shape.paths:
            trace = [] if scene.orbit else None
            path = outlines(
                shape,
                vertices,
                view,
                vis,
                vm.projection_digits,
                scene.orbit and continuous,
                trace,
            )
            if isinstance(path, tuple) and scene.orbit:
                path = "M" + path[0] + "L" + path[1]
            if path:
                output[index, "stroke", ""] = vm.string(path, at) if isinstance(path, str) else path
                if trace:
                    output.sources[index, "stroke", ""] = trace
    return output, continuous


def make_node(vm, shape, name, attrs, children=None):
    at = shape.at
    vm.count_node(at)
    vm.reserve(at, len(name) + 3 + (len(name) + 2 if children else 0))
    attributes = []
    for key, value in attrs.items():
        token = vm.svg_value(value, at)
        vm.reserve(at, len(key) + 4 + len(value.translate(ATTRIBUTE).encode()))
        attributes.append(Attribute(key, token.value, at))
    node = Element(name, SVG, attributes, at, children or [])
    node.drawing = getattr(shape, "drawing", None)
    vm.origins[id(node)] = shape.calls
    vm.locations[at] = (shape.kind, at, shape.calls)
    return node


def animation(vm, shape, orbit, attr, values, continuous):
    at = shape.at
    if vm.optimization:
        track = optimize_track(
            vm,
            at,
            attr,
            values,
            continuous,
            times=orbit.times,
            aligned_uniform=orbit.aligned_uniform,
            allow_fit=continuous or not orbit.preserve_cuts,
        )
        attrs = {"attributeName": attr, **orbit.attributes(optimized=True)}
        attrs["values"] = vm.join(track.values, ";", at)
        if track.discrete:
            attrs["calcMode"] = "discrete"
        if track.times:
            attrs["keyTimes"] = vm.join(track.times, ";", at)
        return make_node(vm, shape, "animate", attrs)
    attrs = {
        "attributeName": attr,
        **orbit.attributes(),
        "values": vm.join(values, ";", at),
    }
    if not continuous:
        attrs["calcMode"] = "discrete"
    if not continuous or orbit.times is not None:
        attrs["keyTimes"] = vm.join([orbit.stamp(i) for i in range(orbit.samples + 1)], ";", at)
    return make_node(vm, shape, "animate", attrs)


def channel(vm, shape, key, values, orbit, continuous, events, shared):
    _, kind, color = key
    attrs = shape.style.copy()
    attrs.pop("id", None)
    children = []

    if shared:
        clock, values, continuous = shared
    else:
        clock, values = expand(vm, shape.at, orbit, values, events)

    def track(attr, series):
        attrs[attr] = series[0]
        if not orbit or not any(v != series[0] for v in series):
            return
        timing = orbit if attr == "fill" else clock
        linear = continuous and attr != "display"
        if attr == "d" and linear and not shared:
            timing, series, linear = path_motion(vm, shape, timing, series)
        children.append(animation(vm, shape, timing, attr, series, linear))

    if kind == "anchor":
        point = shape.kind == "point"
        name = "circle" if point else "text"
        if not point:
            label = Literal("text", shape.label, shape.at)
            vm.count_node(shape.at)
            vm.reserve(shape.at, len(shape.label.translate(TEXT).encode()))
            vm.origins[id(label)] = shape.calls
            children.append(label)
        if None in values:
            track("display", ["none" if p is None else "inline" for p in values])
        for i, k in enumerate(("cx", "cy") if point else ("x", "y")):
            # Hold the outgoing coordinate until the object disappears.
            last = next(p[i] for p in values if p)
            series = []
            for p in values:
                if p:
                    last = p[i]
                series.append(last)
            track(k, series)
    elif isinstance(values[0], tuple):
        name = "line"
        a, b = values[0]
        attrs["x1"], attrs["y1"] = a.split()
        attrs["x2"], attrs["y2"] = b.split()
    else:
        name = "path"
        if kind == "surface":
            if isinstance(color, Island):
                color = color.paint
            if isinstance(color, ColorTrack):
                track("fill", color.values)
                attrs["stroke"] = "none"
            else:
                attrs.update(fill=color, stroke="none")
        else:
            attrs["fill"] = "none"
            if kind == "hidden":
                attrs.update(shape.hidden_style)
            if (
                shape.kind == "mesh"
                and shape.simple_stroke
                and attrs.get("stroke-linecap") == "round"
            ):
                attrs.setdefault("stroke-linejoin", "round")
        if isinstance(values[0], dict):
            name = "circle" if "r" in values[0] else "ellipse"
            attrs.update(values[0])
        else:
            track("d", [v or "M0 0" for v in values])
    if vm.optimization and name == "path":
        attrs["d"] = static_path(vm, shape.at, attrs["d"])
    node = make_node(vm, shape, name, attrs, children)
    if vm.optimization:
        vm.projected.append(node)
    return node


def compatible(a, b):
    """Check contour order as well as the SMIL command sequence."""
    if signature(a) != signature(b):
        return False
    if "A" in a:
        for old, new in zip(a.split("A")[1:], b.split("A")[1:]):
            x, y = old.split(" ", 5), new.split(" ", 5)
            if x[3:5] != y[3:5] or abs(float(x[2]) - float(y[2])) > 90:
                return False
        return True
    # A changing winding or a reordered ring may retain the same command
    # sequence. Interpolating its coordinates can collapse the entire face.
    old = new = None
    for p, q in zip(_VERTEX.finditer(a), _VERTEX.finditer(b)):
        a1, a2 = float(p[2]), float(p[3])
        b1, b2 = float(q[2]), float(q[3])
        if p[1] == "L" and (a1 - old[0]) * (b1 - new[0]) + (a2 - old[1]) * (b2 - new[1]) <= 0:
            return False
        old, new = (a1, a2), (b1, b2)
    return True


_VERTEX = re.compile(r"([ML])([-0-9.]+) ([-0-9.]+)")


def path_motion(vm, shape, clock, values):
    """Linear runs separated by repeated times, never morph incompatible paths."""
    vm.charge(shape.at, len(values) + sum(map(len, values)) // 8, len(values) * 32)
    cuts = set()
    moving = False
    for i, (a, b) in enumerate(pairwise(values), 1):
        if a == b:
            continue
        if not compatible(a, b):
            cuts.add(i)
        elif clock.time(i) > clock.time(i - 1):
            moving = True
    if not cuts:
        return clock, values, True
    if not moving:
        return clock, values, False
    # A cut holds the previous pose right up to the new one. Both poses
    # have the same time at the boundary, so there is no cross-fade.
    samples, times = [], []
    for i, v in enumerate(values):
        time = clock.time(i)
        if i in cuts and times[-1] < time:
            samples.append(samples[-1])
            times.append(time)
        samples.append(v)
        times.append(time)
    return clock.expanded(times), samples, True


def posed_shape(vm, shape, i):
    if not shape.motion:
        return shape
    m = shape.motion[i]
    count = 3 if shape.oval else len(shape.vertices)
    vm.charge(shape.at, count, count * 112)
    if shape.oval:
        c, a, b = shape.oval
        c, a, b = apply(m, c, shape.at), linear(m, a), linear(m, b)
        if any(abs(o) + math.hypot(u, v) > 1e24 for o, u, v in zip(c, a, b)):
            raise invalid(shape.at, "Transformed coordinates exceed the 3D coordinate range")
        return replace(shape, vertices=[], oval=(c, a, b))
    return replace(shape, vertices=[apply(m, p, shape.at) for p in shape.vertices])


def sample_python(vm, scene):
    orbit = scene.orbit
    frames = []
    continuous = True
    for i in range(orbit.samples + 1 if orbit else 1):
        if not scene.dynamic and i and i == orbit.samples and orbit.angle % 360 == 0:
            frames.append(frames[0])
            return frames, continuous, i
        try:
            camera, lens = scene.pose(i)
            posed = scene
            if scene.dynamic:
                posed = copy(scene)
                posed.lens = lens
                posed.shapes = [posed_shape(vm, s, i) for s in scene.shapes]
            data, stable = frame(vm, posed, camera)
        except VelaError as exc:
            exc.frame = i
            for shape in scene.shapes:
                if shape.at == exc.offset:
                    exc.origin, exc.stack = (shape.kind, shape.at), shape.calls
                    break
            raise
        continuous &= stable
        frames.append(data)
    return frames, continuous, len(frames)


def render(vm, scene):
    """Share style, ID and animation assembly across the two numerical kernels."""
    pinned = pinned_shapes(scene) if scene.orbit else set()
    linked = assemblies(vm, scene, pinned)
    scene = separate_islands(vm, scene, linked)
    plan = Schedule(linked, compatible)
    steps, allocated = vm.steps, vm.allocated
    frames, continuous = vm.backend3d.sample(vm, scene, sample_python)
    extra = (
        {}
        if continuous and not linked
        else refine(
            vm,
            scene,
            frames,
            sample_python,
            vm.steps - steps,
            vm.allocated - allocated,
            pinned,
            plan,
        )
    )
    return assemble(vm, scene, frames, extra, pinned, plan)


def shadow_tracks(vm, scene, orbit):
    """An opaque union per receiver is painted once through its final visibility clip."""
    if not any(s.receiver for s in scene.shapes):
        return {}
    tracks = {}
    count = orbit.samples + 1 if orbit else 1
    for i in range(count):
        try:
            paths = scene.native.shadow_paths(vm, scene, i, *scene.pose(i))
        except VelaError as exc:
            exc.frame = i
            raise
        for index, path in paths.items():
            if not path:
                continue
            if index not in tracks:
                vm.charge(scene.at, count, 16 * count)
                tracks[index] = ["M0 0"] * count
            tracks[index][i] = path
    return tracks


def shadow_node(vm, shape, orbit, values):
    attrs = {"d": values[0], "fill": "#000", "fill-opacity": "0.25",
             "clip-path": f"url(#{shape.clip_id})", "stroke": "none", "fill-rule": "nonzero"}
    children = []
    if orbit and any(v != values[0] for v in values):
        clock, paths, linear = path_motion(vm, shape, orbit, values)
        children.append(animation(vm, shape, clock, "d", paths, linear))
    node = make_node(vm, shape, "path", attrs, children)
    if vm.optimization:
        vm.projected.append(node)
    return node


def assemble(vm, scene, frames, extra, pinned, plan):
    orbit = scene.orbit
    if orbit:
        orbit = replace(orbit, preserve_cuts=True)
    keys = defaultdict(dict)
    for data in frames:
        for key in data:
            keys[key[0]][key] = None
    for key in extra:
        keys[key[0]][key] = None
    for key in plan.seen:
        keys[key[0]][key] = None
    shared = plan.tracks(vm, scene, frames, keys)
    # A visible line in front of a later surface must stay in front, even
    # when authored first. Only the surviving part of each stroke is emitted.
    definitions = []
    layers = {"surface": [], "hidden": [], "stroke": [], "anchor": []}
    shadows = shadow_tracks(vm, scene, orbit)
    for index, shape in enumerate(scene.shapes):
        try:
            channels = defaultdict(list)
            surfaces = []
            for key in keys[index]:
                if key[1] == "stroke" and shape.style.get("stroke") == "none":
                    continue
                if plan.owner(key) is not None and key not in shared:
                    continue
                vm.charge(shape.at, len(frames), len(frames) * 24)
                values = [data.get(key) for data in frames]
                stable = bool(orbit) and index not in pinned
                node = channel(
                    vm, shape, key, values, orbit, stable, extra.get(key), shared.get(key)
                )
                channels[key[1]].append(node)
                if shape.panel and key[1] == "surface":
                    surfaces.append((key[2], node, values))
            shadow = shadows.get(index)
            if shadow is not None and channels.get("surface") and not shape.clip_id:
                shape = replace(shape, clip_id=f"__vela_plane_{vm.panel_count}_shadow")
                vm.panel_count += 1
            if shape.clip_id is not None:
                definitions.append(visible_clip(vm, shape, channels.get("surface", ()), make_node))
            if shape.panel:
                from .panels import draw

                channels["surface"] = draw(vm, scene, shape, surfaces, make_node)
            if shadow is not None and channels.get("surface") and shape.clip_id:
                channels["surface"].append(shadow_node(vm, shape, orbit, shadow))
            if "id" in shape.style:
                primary = next((kind for kind in layers if kind in channels), "surface")
                channels[primary] = [
                    make_node(vm, shape, "g", {"id": shape.style["id"]}, channels[primary])
                ]
            for kind, nodes in channels.items():
                layers[kind].extend(nodes)
        except VelaError as error:
            error.origin = (shape.kind, shape.at)
            error.stack = shape.calls
            raise
    yield from definitions
    for nodes in layers.values():
        yield from nodes
