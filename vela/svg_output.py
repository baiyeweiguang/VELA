"""Optional whole-document passes on standalone SVG output."""

import re
from collections import defaultdict
from dataclasses import replace

from .model import SVG, Attribute, Element, Literal
from .svg_reuse import Reuse, drawable, static_scene, suffix
from .tracks import optimize_track, static_path

# Only these tokens can enter a CSS rule. Never copy arbitrary SVG strings
# (notably declarations, CSS escapes, comments, and external URLs) into CSS.
_COLOR = re.compile(r"#[0-9a-fA-F]{3,8}|[a-zA-Z]+|url\(#[a-zA-Z_][\w.-]*\)", re.ASCII)
_NUMERIC = re.compile(r"(?:\d+(?:\.\d*)?|\.\d+)(?:px|%)?", re.ASCII)
_ALLOWED = {
    "fill": _COLOR,
    "stroke": _COLOR,
    "opacity": _NUMERIC,
    "stroke-width": _NUMERIC,
    "stroke-opacity": _NUMERIC,
    "stroke-miterlimit": _NUMERIC,
    "stroke-linejoin": re.compile("miter|round|bevel"),
    "stroke-linecap": re.compile("butt|round|square"),
}

_STATIC_PAINT = {
    **_ALLOWED,
    "stroke-dasharray": re.compile(
        r"(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?: +(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+))*"
    ),
}


def _safe(nodes, authored):
    stack = list(nodes)
    while stack:
        node = stack.pop()
        if isinstance(node, Literal):
            if node.kind == "pi":
                return False
            continue
        if node.local in ("style", "script", "foreignObject", "link", "handler"):
            return False
        if node.namespace == SVG and node.local == "path":
            authored.append(node)
        for attr in node.attributes:
            if (
                attr.name == "attributeName"
                and attr.value.strip() == "d"
                and any(a.name.split(":")[-1] == "href" for a in node.attributes)
            ):
                return False
            if attr.name in ("class", "style", "xml:base") or attr.name.lower().startswith("on"):
                return False
            if attr.name == "attributeName" and attr.value.strip() in ("class", "style"):
                return False
        stack.extend(node.children)
    return True


def _replace(node, name, value):
    for i, old in enumerate(node.attributes):
        if old.name == name:
            node.attributes[i] = Attribute(name, value, old.offset)
            return
    node.attributes.append(Attribute(name, value, node.offset))


def _polyline(vm, node):
    # Only a single default-linear d animation with a local target can use
    # this clock. Never infer the semantics of additive, paced or spline data.
    base = next((a.value for a in node.attributes if a.name == "d"), None)
    if not base or not base.startswith("M"):
        return False
    compact = static_path(vm, node.offset, base, authored=True)
    if compact is None:
        return False
    if node.children:
        anim = node.children[0]
        if (
            len(node.children) != 1
            or not isinstance(anim, Element)
            or (anim.namespace, anim.local) != (SVG, "animate")
            or anim.children
        ):
            return False
        attrs = {a.name: a.value for a in anim.attributes}
        if (
            attrs.get("attributeName") != "d"
            or attrs.get("calcMode", "linear") != "linear"
            or attrs.keys()
            - {
                "attributeName",
                "values",
                "begin",
                "end",
                "dur",
                "fill",
                "repeatCount",
                "repeatDur",
                "calcMode",
                "restart",
            }
        ):
            return False
        values = attrs.get("values", "")
        if not 1 <= values.count(";") <= 2048:
            return False
        track = optimize_track(vm, anim.offset, "d", values.split(";"), True, authored=True)
        if track is None:
            return False
        if track.cost() < len(values):
            _replace(anim, "values", vm.join(track.values, ";", anim.offset))
            if track.times:
                _replace(anim, "keyTimes", vm.join(track.times, ";", anim.offset))
            vm.byte_count -= len(values) - track.cost()
    if len(compact) < len(base):
        _replace(node, "d", compact)
        vm.byte_count -= len(base) - len(compact)
    vm.svg_stats["paths_2d"] += 1
    return True


def finish_svg(vm, root):
    vm.charge(root.offset, vm.node_count, 16 * vm.node_count)
    authored = []
    safe = _safe(vm.document.nodes, authored)
    items = vm.projected
    if safe and vm.optimize_2d:
        generated = {id(n) for n in items}
        items = items + [n for n in authored if id(n) not in generated and _polyline(vm, n)]
    if vm.optimize_2d and not vm.projected and static_scene(vm, root):
        reuse = Reuse(vm, root)
        reuse.factor(_STATIC_PAINT.keys())
        _pool_styles(vm, root, list(drawable(root)), reuse)
    elif safe:
        _pool_styles(vm, root, items)


def _rule(paint, name):
    return "." + name + "{" + ";".join(k + ":" + v for k, v in paint) + "}"


def _gain(paint, count, name):
    per_node = sum(4 + len(k) + len(v) for k, v in paint) - 9 - len(name)
    rule_size = len(name) + 2 + sum(len(k) + len(v) + 2 for k, v in paint)
    return count * per_node - rule_size


def _pool_styles(vm, root, items, reuse=None):
    if len(items) < 2 or vm.node_count + 2 > vm.limits.nodes:
        return
    vm.charge(root.offset, len(items), (512 if reuse else 128) * len(items))
    groups = defaultdict(list)
    allowed = _STATIC_PAINT if reuse else _ALLOWED
    for node in items:
        paint = tuple(
            sorted(
                (a.name, a.value)
                for a in node.attributes
                if a.name in allowed and allowed[a.name].fullmatch(a.value)
            )
        )
        if paint:
            groups[paint].append(node)
            # A palette can still be shared when opacity and line weight vary.
            if reuse:
                for key in ("opacity", "stroke-width"):
                    common = tuple(pair for pair in paint if pair[0] != key)
                    if common and common != paint:
                        groups[common].append(node)
                    paint = common
    batches = groups.items()
    if reuse:
        batches = sorted(batches, key=lambda b: -_gain(b[0], len(b[1]), "v0"))
    used = set()
    rules, edits = [], []
    saved = 0
    for paint, nodes in batches:
        if len(nodes) < 2:
            continue
        name = "v" + suffix(len(rules)) if reuse else f"v{len(rules)}"
        batch = [n for n in nodes if id(n) not in used]
        gain = _gain(paint, len(batch), name)
        if len(batch) < 2 or gain <= 0:
            continue
        rules.append(_rule(paint, name))
        saved += gain
        values = dict(paint)
        for n in batch:
            used.add(id(n))
            attrs = [a for a in n.attributes if a.name not in values]
            attrs.append(Attribute("class", name, n.offset))
            edits.append((n, replace(n, attributes=attrs)))
    tag = root.name[:-3] + "style"  # Also preserve a prefixed SVG namespace.
    saved -= 2 * len(tag.encode()) + 5
    if saved <= 0 or sum(map(len, rules)) > vm.limits.string:
        return
    source = edits[0][0]
    at = source.offset
    text = Literal("text", vm.string("".join(rules), at), at)
    style = Element(tag, SVG, [], at, [text])
    if reuse:
        if not reuse.accept(style, edits, [(style, source), (text, source)]):
            return
    else:
        vm.count_node(at)
        vm.count_node(at)
        vm.origins[id(text)] = vm.origins[id(style)] = vm.origins[id(source)]
        for node, new in edits:
            node.attributes = new.attributes
        root.children.append(style)
        vm.byte_count -= saved
    vm.svg_stats["style_rules"] = len(rules)
    vm.svg_stats["style_bytes_saved"] = saved
