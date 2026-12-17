"""Conservative structural sharing for standalone, static SVGs."""

import re
import zlib
from collections import defaultdict
from dataclasses import replace

from ..common.errors import VelaError
from ..provenance import expansion_counts
from .checks import path_signature
from .model import SVG, Attribute, Element, Literal
from .serializer import ATTRIBUTE, _parts

_SHAPES = frozenset("g path circle ellipse line polygon polyline rect use".split())
_STATIC = _SHAPES.union(
    """defs symbol stop linearGradient radialGradient clipPath mask filter pattern feTurbulence
    feColorMatrix feDisplacementMap feGaussianBlur feBlend feOffset feMerge feMergeNode
    title desc text tspan""".split()
)
_FIXED = frozenset(
    """id style clip-path mask filter marker marker-start marker-mid marker-end
    vector-effect transform-origin transform-box pointer-events cursor display visibility""".split()
)
_BLEND = re.compile(r"mix-blend-mode:(?:screen|multiply|overlay|soft-light)")
_LOCAL = re.compile(r"#[a-zA-Z_][\w.-]*", re.ASCII)
_URL = re.compile(r"url\(#[\w.-]+\)", re.ASCII)


def _walk(root):
    stack = [root]
    while stack:
        node = stack.pop()
        yield node
        if isinstance(node, Element):
            stack.extend(reversed(node.children))


def static_scene(vm, root):
    """Do not change the DOM observed by scripts, selectors, animation or external references."""
    if (
        len(vm.document.nodes) != 1
        or root.name != "svg"
        or vm.references.pending
        or vm.references.duplicates
    ):
        return False
    for n in _walk(root):
        if isinstance(n, Literal):
            if n.kind not in ("comment", "text"):
                return False
            continue
        if n.namespace != SVG or (n is not root and n.name not in _STATIC):
            return False
        for a in n.attributes:
            k, v = a.name, a.value
            if ":" in k or k == "class" or k.lower().startswith("on"):
                return False
            if n is not root and (k in ("tabindex", "role", "xmlns") or k.startswith("aria-")):
                return False
            if k == "style" and not _BLEND.fullmatch(v):
                return False
            if k == "href" and not _LOCAL.fullmatch(v):
                return False
            lower = v.lower()
            if "var(" in lower or "\\" in v:
                return False
            if "url(" in lower:
                if not _URL.fullmatch(v):
                    return False
            # A generated <use> becomes the nearest paint context, even for
            # descendants of an authored <use>. Ignore IDs inside local URLs.
            elif k in ("fill", "stroke") and ("context-fill" in lower or "context-stroke" in lower):
                return False
    return True


def drawable(root):
    """Never rewrite inside authored definitions, paint servers or clipping paths."""
    stack = list(reversed(root.children))
    while stack:
        n = stack.pop()
        if isinstance(n, Element) and n.name in _SHAPES:
            if not any(a.name in _FIXED for a in n.attributes):
                yield n
            stack.extend(reversed(n.children))


def _attr_bytes(a):
    return 4 + len(a.name.encode()) + len(a.value.translate(ATTRIBUTE).encode())


def _markup_size(n):
    # Markup for a single element, excluding its children. Only the ASCII
    # names in _SHAPES enter this calculation.
    return (
        len(n.name)
        + 3
        + sum(map(_attr_bytes, n.attributes))
        + (len(n.name) + 2 if n.children else 0)
    )


def _groups(nodes):
    # Intern exact keys bottom up. Only the outer transform can differ. Child
    # order and all descendant transforms participate in the parent's key.
    intern, serial, sizes = {}, {}, {}
    groups = defaultdict(list)
    for n in reversed(nodes):
        if any(id(c) not in serial for c in n.children):
            continue
        children = tuple(serial[id(c)] for c in n.children)
        attrs = tuple(sorted((a.name, a.value) for a in n.attributes))
        key = n.name, attrs, children
        serial[id(n)] = intern.setdefault(key, len(intern))
        size = _markup_size(n) + sum(sizes[id(c)] for c in n.children)
        sizes[id(n)] = size
        if n.name == "g" and children:
            shell = tuple(pair for pair in attrs if pair[0] != "transform")
            cost = size - sum(_attr_bytes(a) for a in n.attributes if a.name == "transform")
            groups[cost, shell, children].append(n)

    # Try larger subtrees first. Do not serialize a deep subtree once per ancestor.
    batches = [(batch, key[0]) for key, batch in groups.items() if len(batch) > 1]
    for batch, cost in sorted(batches, key=lambda pair: -pair[1]):
        batch.reverse()
        yield batch, cost


def _paths(nodes, paint):
    # Only move geometry to the definition. Paint inherits through the use
    # and opacity/transform are applied once on the instance.
    paths = defaultdict(list)
    allowed = paint | {"d", "transform", "stroke-dashoffset"}
    for n in nodes:
        if n.name == "path" and not n.children and all(a.name in allowed for a in n.attributes):
            d = next((a for a in n.attributes if a.name == "d"), None)
            if d and d.value:
                paths[d.value].append(n)
    for data, batch in paths.items():
        if len(batch) > 1:
            yield batch, len('<path d=""/>') + len(data.translate(ATTRIBUTE).encode())


def suffix(i):
    alphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
    return (suffix(i // 62 - 1) if i >= 62 else "") + alphabet[i % 62]


def _attr(n, key, value):
    return Attribute(key, value, n.offset)


def _use(n, name, attrs):
    return Element("use", SVG, [_attr(n, "href", "#" + name), *attrs], n.offset)


def _measure(vm, root, replacements=None):
    """Count actual UTF-8 and gzip bytes with bounded buffering and cancellation."""
    vm.charge(root.offset, vm.node_count, 320 * 1024)
    compressor = zlib.compressobj(9, wbits=31)
    buf = bytearray()
    raw = packed = 0
    for piece in _parts(vm.document, replacements):
        buf.extend(piece.encode())
        if len(buf) >= 65536:
            vm.charge(root.offset, len(buf) // 64, 2 * len(buf))
            raw += len(buf)
            packed += len(compressor.compress(buf))
            buf.clear()
    vm.charge(root.offset, 1 + len(buf) // 64, 2 * len(buf))
    return raw + len(buf), packed + len(compressor.compress(buf)) + len(compressor.flush())


class Reuse:
    """Apply disjoint rewrites one stage at a time, retaining only measured wins."""

    def __init__(self, vm, root):
        self.vm, self.root = vm, root
        self.size = None
        self.serial = 0

    def accept(self, extra, edits, created):
        vm, root = self.vm, self.root
        if not edits or vm.node_count + len(created) > vm.limits.nodes:
            return False
        if self.size is None:
            self.size = _measure(vm, root)
        overlay = {id(n): new for n, new in edits}
        overlay[id(root)] = replace(root, children=[*root.children, extra])
        size = _measure(vm, root, overlay)
        if size[0] >= self.size[0] or size[1] > self.size[1]:
            return False

        # Count authored children before collapsing entire groups into one
        # template. Every use keeps the caller's own arguments and loop path.
        if vm.expansion_counts is None and any(n.children for n, _ in edits):
            vm.expansion_counts = expansion_counts(vm, (n for n in _walk(root) if isinstance(n, Element)))
        for new, source in created:
            vm.count_node(new.offset)
            vm.origins[id(new)] = vm.origins.get(id(source), ())
        # Keep each instance's identity, source offset and macro call stack.
        for node, new in edits:
            node.name, node.attributes, node.children = new.name, new.attributes, new.children
        root.children.append(extra)
        vm.byte_count = size[0]
        vm.svg_stats["reuse_bytes_saved"] += self.size[0] - size[0]
        vm.svg_stats["reuse_gzip_bytes_saved"] += self.size[1] - size[1]
        self.size = size
        return True

    def _name(self):
        while "r" + suffix(self.serial) in self.vm.references.ids:
            self.serial += 1
        return "r" + suffix(self.serial)

    def _commit(self, kind, defs, edits, created):
        if not defs:
            return []
        wrapper = Element("defs", SVG, [], self.root.offset, defs)
        created.append((wrapper, self.root))
        if not self.accept(wrapper, edits, created):
            self.serial = 0
            return []
        # All IDs are fresh. Original references and their targets survive
        # every rewrite, and the only new references point to these definitions.
        for n in defs:
            self.vm.references.register(n)
        self.vm.svg_stats[kind + "_defs"] = len(defs)
        self.vm.svg_stats[kind + "_uses"] = len(edits)
        return defs

    def _share(self, kind, batches):
        defs, edits, created = [], [], []
        hidden = set()

        def shared(a):
            return a.name != "transform" if kind == "group" else a.name == "d"

        for batch, cost in batches:
            batch = [n for n in batch if id(n) not in hidden]
            if len(batch) < 2:
                continue
            name = self._name()
            # Instance-specific attributes have exactly the same encoded cost
            # on both sides. The final measurement also pays for the defs tag.
            saving = (
                (len(batch) - 1) * cost
                - len(f' id="{name}"')
                - len(batch) * len(f'<use href="#{name}"/>')
            )
            if saving <= 0 or len(name) + 1 > self.vm.limits.string:
                continue
            first = batch[0]
            attrs = [_attr(first, "id", name), *(a for a in first.attributes if shared(a))]
            template = replace(first, attributes=attrs)
            defs.append(template)
            created.append((template, first))
            self.serial += 1
            for n in batch:
                edits.append((n, _use(n, name, (a for a in n.attributes if not shared(a)))))
                if kind == "group":
                    hidden.update(id(c) for c in _walk(n))
        return self._commit(kind, defs, edits, created)

    def factor(self, paint):
        vm = self.vm
        vm.charge(self.root.offset, 3 * vm.node_count, 1024 * vm.node_count + vm.byte_count)
        groups = self._share("group", _groups(list(drawable(self.root))))

        def live():
            yield from drawable(self.root)
            for group in groups:
                yield from drawable(group)

        if vm.svg_target == "chromium":
            self._layers(live(), paint)
        self._share("path", _paths(live(), paint))

    def _layers(self, nodes, paint):
        vm = self.vm
        vm.charge(self.root.offset, vm.node_count, 512 * vm.node_count + 2 * vm.byte_count)
        defs, edits, created = [], [], []
        for batch in _stacks(nodes, paint):
            name = self._name()
            first, _ = batch[0]
            # One variable for the curve. Only varying numeric values need
            # additional parameters. Constant paint stays on the template.
            params = [(0, "d")]
            paths = []
            for i, path in enumerate(first.children):
                keep, css = [], ["d:var(--a)"]
                for a in path.attributes:
                    if a.name == "d":
                        continue
                    if all(values[i][a.name] == a.value for _, values in batch):
                        keep.append(a)
                    else:
                        css.append(a.name + ":var(--" + suffix(len(params)) + ")")
                        params.append((i, a.name))
                keep.append(_attr(path, "style", ";".join(css)))
                paths.append(replace(path, attributes=keep))
            template = replace(
                first, attributes=[_attr(first, "id", name), *first.attributes], children=paths
            )
            uses = []
            for g, values in batch:
                args = ["--a:path('" + values[0]["d"] + "')"]
                for j, (i, k) in enumerate(params[1:], 1):
                    args.append("--" + suffix(j) + ":" + values[i][k])
                uses.append((g, _use(g, name, [_attr(g, "style", ";".join(args))])))
            if any(len(n.attributes[-1].value) > vm.limits.string for n in paths) or any(
                len(n.attributes[-1].value) > vm.limits.string for _, n in uses
            ):
                continue
            if sum(_layer_size(g) - _layer_size(u) for g, u in uses) <= _layer_size(template):
                continue
            self.serial += 1
            defs.append(template)
            created.append((template, first))
            created.extend(zip(paths, first.children, strict=True))
            edits.extend(uses)
        self._commit("layer", defs, edits, created)


def _layer_size(n):
    # Layer stacks have a fixed depth and only contain elements.
    return sum(map(_markup_size, _walk(n)))


# Only these ASCII tokens may enter a generated CSS custom property. In
# particular no quotes, escapes, semicolons or function calls are accepted.
_NUMBER = re.compile(r"-?(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)")
_DATA = re.compile(r"[MmZzLlHhVvCcSsQqTtAaEe0-9., +\-]+")
_VARIABLE = {"opacity", "stroke-width", "stroke-dashoffset"}


def _stacks(nodes, paint):
    """Match stacks of 2–32 strokes sharing a curve, for Chromium only."""
    allowed = paint | {"d", "transform", "stroke-dashoffset"}
    stacks = defaultdict(list)
    for g in nodes:
        if g.name != "g" or not 2 <= len(g.children) <= 32:
            continue
        if any(not isinstance(n, Element) or n.name != "path" or n.children for n in g.children):
            continue
        shell = tuple(sorted((a.name, a.value) for a in g.attributes))
        if any(k not in ("fill", "stroke", "stroke-linejoin", "stroke-linecap") for k, _ in shell):
            continue
        rows = [{a.name: a.value for a in c.attributes} for c in g.children]
        d = rows[0].get("d", "")
        if not _DATA.fullmatch(d) or any(row.keys() - allowed or row.get("d") != d for row in rows):
            continue

        # An SVG d attribute can render the valid prefix of a malformed
        # path, while CSS path() rejects the entire value.
        try:
            path_signature(d, _attr(g, "d", d))
        except VelaError:
            continue

        def fixed(k, v):
            return None if k == "d" or (k in _VARIABLE and _NUMBER.fullmatch(v)) else v

        key = tuple(tuple(sorted((k, fixed(k, v)) for k, v in row.items())) for row in rows)
        stacks[shell, key].append((g, rows))
    return (batch for batch in stacks.values() if len(batch) > 1)
