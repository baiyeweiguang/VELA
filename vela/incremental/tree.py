"""Portable SVG trees with current-build source maps and projection identities."""

from dataclasses import fields

from ..provenance import Drawing, Frames
from ..space3d.core.motion import ColorTrack
from ..svg.model import Attribute, Element, Literal
from .inputs import Anchors, Uncacheable
from .store import fingerprint


def context(sink, positions):
    clock = sink.timeline
    if clock:
        positions.extend(a.offset for a in clock.defaults)
        # Different authored instants can round to identical SVG keyTimes.
        ratios = [r.as_integer_ratio() for r in clock.ratios] if clock.ratios else None
    parent = sink.parent
    return [
        sink.lexical, sink.actual, bool(sink.canvas),
        [parent.name, parent.namespace, [(a.name, a.value, a.namespace) for a in parent.attributes]]
        if parent else None,
        [clock.samples, clock.times, ratios, [(a.name, a.value) for a in clock.defaults]] if clock else None,
    ]


def scene_inputs(vm, scene):
    """Fingerprint the evaluated scene, including shared transforms and occlusion groups."""
    anchors = Anchors([scene.at])
    groups, motion, tracks = {}, {}, []

    def group(item):
        return None if item is None else groups.setdefault(id(item), len(groups))

    def track(item):
        if item is not None:
            if id(item) not in motion:
                motion[id(item)] = len(tracks)
                tracks.append(item)
            return motion[id(item)]

    def props(obj):
        if obj is not None:
            return [getattr(obj, f.name) for f in fields(obj) if f.name not in ("at", "calls")]

    def source(item):
        anchors.add(item.at)
        for _, at in item.calls:
            anchors.add(at)
        return [name for name, _ in item.calls]

    shapes = []
    artwork = {}
    for shape in scene.shapes:
        panel = None
        if shape.panel is not None:
            p = shape.panel
            # Projectors only observe whether artwork exists. The source SVG
            # subtree has already been evaluated (and charged) on this build.
            panel = [p.box, p.tolerance, p.uv, bool(p.content), vm.panel_count]
            if p.content:
                artwork[id(p.content)] = len(shapes), len(p.content)
        faces = [(indices, ["colors", group(color), color.values]
                  if isinstance(color, ColorTrack) else color) for indices, color in shape.faces]
        shapes.append([source(shape), shape.kind, shape.style, shape.vertices, faces,
                       shape.paths, shape.label, shape.oval, shape.simple_stroke,
                       track(shape.motion), shape.clip_id, group(shape.motion_group), panel,
                       [group(x) for x in shape.scopes], shape.groups, shape.materials,
                       shape.contours, shape.crease_angle, shape.hidden_style, shape.shadow,
                       shape.receiver, vm.panel_count if shape.receiver else None])
    if scene.orbit:
        anchors.add(scene.orbit.at)
    key = [scene.viewport, source(scene.camera), props(scene.camera), props(scene.lens),
           scene.light, props(scene.orbit), scene.dynamic, scene.lights, scene.sources, scene.source_tracks,
           [props(c) for c in scene.cameras or ()], [props(l) for l in scene.lenses or ()],
           shapes, tracks, [anchors.index(at) for at in anchors.positions]]
    return fingerprint(key), anchors, artwork


def pack(vm, nodes, anchors, projected, *, shapes=None, prefix=()):
    """Flat preorder avoids recursion even for deeply nested documents."""
    index = anchors.index
    used, indices, flat = {}, {}, []
    shape_ids = {s.drawing: i for i, s in enumerate(shapes or ())}
    frames = Frames(lambda at, i, values: (index(at), i, values))

    def calls(stack):
        return [(name, index(at)) for name, at in stack]

    def location(at):
        if at in vm.locations and at not in used:
            name, pos, stack = vm.locations[at]
            used[at] = (index(at), name, index(pos), calls(stack))
        return index(at)

    pending = list(reversed(nodes))
    while pending:
        obj = pending.pop()
        indices[id(obj)] = len(flat)
        at = location(obj.offset)
        stack = calls(vm.origins.get(id(obj), ()))
        if isinstance(obj, Literal):
            flat.append([at, stack, obj.kind, obj.value, obj.target])
        else:
            attrs = [(a.name, a.value, location(a.offset), a.namespace) for a in obj.attributes]
            drawing = obj.drawing
            if drawing is not None:
                if shapes is None:
                    drawing = drawing.encode(index, frames, prefix)
                else:
                    # A projection cache hit must use the *current* arguments
                    # and field positions even when geometry did not change.
                    if drawing not in shape_ids:
                        raise Uncacheable
                    drawing = shape_ids[drawing]
            flat.append([at, stack, obj.name, obj.namespace, attrs, len(obj.children), drawing])
            pending.extend(reversed(obj.children))
    if any(id(obj) not in indices for obj in projected):
        raise Uncacheable
    return flat, list(used.values()), [indices[id(obj)] for obj in projected], frames.rows


def unpack(vm, data, anchors, *, shapes=None, prefix=()):
    flat, locations, projected, paths = data
    pos = anchors.positions
    traces = [prefix]
    for parent, (at, i, values) in paths:
        traces.append((*traces[parent], (pos[at], i, values)))

    def calls(items):
        return tuple((name, pos[at]) for name, at in items)

    roots, nodes, parents = [], [], []
    for row in flat:
        at, frames, name, value, content = row[:5]
        if len(row) == 5:
            node = Literal(name, value, pos[at], content)
        else:
            attrs = [Attribute(k, v, pos[i], ns) for k, v, i, ns in content]
            node = Element(name, value, attrs, pos[at])
            if row[6] is not None:
                node.drawing = (shapes[row[6]].drawing if shapes is not None
                                else Drawing.decode(row[6], pos, traces))
        nodes.append(node)
        vm.origins[id(node)] = calls(frames)
        if parents:
            parent, left = parents.pop()
            parent.children.append(node)
            if left > 1:
                parents.append((parent, left - 1))
        else:
            roots.append(node)
        if len(row) == 7 and row[5]:
            parents.append((node, row[5]))
    for at, name, origin, frames in locations:
        vm.locations[pos[at]] = name, pos[origin], calls(frames)
    vm.projected.extend(nodes[i] for i in projected)
    return roots
