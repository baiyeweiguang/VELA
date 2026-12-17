"""Trace authored headers and expansions independently of SVG serialization."""

from __future__ import annotations

import math
from collections import Counter
from dataclasses import dataclass, field
from itertools import islice


def bindings(env, names):
    """Snapshot a bounded set of scalar bindings without observing extra VM reads."""
    result = {}
    for name in islice(names, 16):
        value = env[name].value
        if len(name) <= 80 and (
            value is None or type(value) is bool
            or type(value) is float and math.isfinite(value)
            or type(value) is str and len(value) <= 96 and value.isprintable()
        ):
            result[name] = value
    return result


@dataclass(eq=False, slots=True)
class Drawing:
    """Shared by every output fragment of one authored primitive."""

    trace: tuple
    fields: dict = field(default_factory=dict)

    def record(self, name, kind, at, expr):
        previous = self.fields.get(name)
        binding = expr.args[0] if expr.kind == "id" else None
        self.fields[name] = (kind, at, expr.at, binding, previous[-1] + 1 if previous else 0)

    def encode(self, index, frames, prefix):
        # The caller's current loop/argument values must survive cache hits.
        trace = frames.intern(self.trace[len(prefix):])
        fields = [(name, kind, index(at), index(value), ref, count)
                  for name, (kind, at, value, ref, count) in self.fields.items()]
        return trace, fields

    @classmethod
    def decode(cls, row, pos, traces):
        trace, fields = row
        return cls(
            traces[trace],
            {name: (kind, pos[at], pos[value], ref, count)
             for name, kind, at, value, ref, count in fields},
        )


class Frames:
    """Store a shared expansion path once, in parent-before-child order."""

    def __init__(self, encode):
        self.encode = encode
        self.rows = []
        self.indices = {}

    def intern(self, trace):
        parent = 0
        for frame in trace:
            # Sinks share the same immutable prefix, even across sibling nodes.
            key = id(frame)
            if key not in self.indices:
                self.rows.append([parent, self.encode(*frame)])
                self.indices[key] = len(self.rows)
            parent = self.indices[key]
        return parent


def expansion_counts(vm, nodes):
    """Count distinct source expansions, not projected fragments or SVG templates."""
    by_source, by_call, seen = Counter(), Counter(), set()
    for node in nodes:
        drawing = node.drawing
        if drawing is None or drawing in seen:
            continue
        seen.add(drawing)
        stack = vm.origins.get(id(node))
        by_source[node.offset] += 1
        by_call[node.offset, stack[-1][1] if stack else None] += 1
    return by_source, by_call


def inspection(vm, nodes):
    """Index final elements in DOM order, interning repeated headers and fragments."""
    def frame(at, i, values):
        if i is None:
            return {"args": values}
        loc = vm.sources.position(at)
        if not vm.module_graph:
            del loc["file"]
        return dict(loc, index=i, bindings=values)

    frames = Frames(frame)
    identities, layouts = {}, {}
    instances, headers, elements = [], [], []
    by_source, by_call = vm.expansion_counts or expansion_counts(vm, nodes)
    for node in nodes:
        drawing = node.drawing
        if drawing is None:
            elements.append(None)
            continue
        number = identities.setdefault(drawing, len(instances))
        elements.append(number)
        if number < len(instances):
            continue
        layout = tuple(drawing.fields.items())
        header = layouts.setdefault(layout, len(headers))
        if header == len(headers):
            fields = {}
            for name, (kind, at, value, ref, count) in layout:
                # The name and expression are both in the element's source file.
                src = vm.sources.lookup(at)
                info = src.position(at - src.base)
                del info["file"]
                info["kind"] = kind
                if value != at:
                    info["value_offset"] = value - src.base
                if ref is not None:
                    info["binding"] = ref
                if count:
                    info["overrides"] = count
                fields[name] = info
            headers.append(fields)
        stack = vm.origins.get(id(node))
        site = stack[-1][1] if stack else None
        instances.append({
            "header": header, "frame": frames.intern(drawing.trace),
            "instances": by_source[node.offset],
            "callsite_instances": by_call[node.offset, site],
        })
    return {"elements": elements, "instances": instances, "headers": headers, "frames": frames.rows}


def describe(result, data, index, *, brief=False):
    """Enrich a single live or offline lookup without expanding the entire map."""
    if not data:
        return result
    number = data["elements"][index]
    if number is None:
        return result
    if type(number) is not int or number < 0:
        raise ValueError("Invalid drawing instance in the manifest")
    row = data["instances"][number]
    header = row["header"]
    if type(header) is not int or header < 0:
        raise ValueError("Invalid field source in the manifest")
    path = []
    frame = row["frame"]
    while frame:
        if type(frame) is not int or frame < 1:
            raise ValueError("Invalid expansion path in the manifest")
        parent, values = data["frames"][frame - 1]
        if type(parent) is not int or not 0 <= parent < frame:
            raise ValueError("Invalid expansion parent in the manifest")
        path.append(values)
        frame = parent
    loops = []
    depth = 0
    for values in reversed(path):
        if "args" in values:
            result["calls"][depth]["args"] = values["args"]
            depth += 1
        elif not brief:
            loops.append(dict(values, depth=depth))
    if brief:
        return result
    result.update(instance=number, instances=row["instances"],
                  callsite_instances=row["callsite_instances"], fields=data["headers"][header])
    if loops:
        result["loops"] = loops
    return result
