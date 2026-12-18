"""Bounded structural hints for comparing two SVGs, independent of pixel equality."""

from __future__ import annotations

import hashlib
import math
from collections import Counter
from dataclasses import dataclass
from itertools import chain
from urllib.parse import unquote
from xml.etree.ElementTree import Element

from ..common.errors import VelaError
import re
from ..svg.model import SVG, XLINK, XML, Attribute

ANIMATIONS = {"animate", "animateMotion", "animateTransform"}
NUMBER = re.compile(r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?")
def problem(attr, reason, code="E_SVG_VALUE", **details):
    error = VelaError(attr.offset, f"{attr.name}: {reason}", code)
    error.details.update(attribute=attr.name, **details)
    return error


def parts(attr):
    fields = attr.value.split(";")
    if fields and not fields[-1].strip():
        fields.pop()
    if not fields or any(not p.strip() for p in fields):
        raise problem(attr, "The sequence contains an empty entry", "E_SVG_ANIMATION")
    return fields


def times_of(attr, mode):
    values = []
    for i, text in enumerate(parts(attr)):
        text = text.strip()
        if not NUMBER.fullmatch(text) or not 0 <= (t := float(text)) <= 1:
            raise problem(attr, f"Entry {i + 1} must be in [0,1]", "E_SVG_ANIMATION")
        if not values and t != 0 or values and t < values[-1]:
            raise problem(attr, "The sequence must start at 0 and be nondecreasing", "E_SVG_ANIMATION")
        values.append(t)
    if mode in ("linear", "spline") and len(values) > 1 and values[-1] != 1:
        raise problem(attr, "Linear and spline animations must end at 1", "E_SVG_ANIMATION")
    return values


# SVG clock values include minutes, hours and the two colon-separated formats.
_CLOCK = re.compile(r"([0-9]+(?:\.[0-9]*)?|\.[0-9]+)\s*(ms|s|min|h)?")
_COLON_CLOCK = re.compile(r"(?:[0-9]{2,}:)?[0-5][0-9]:[0-5][0-9](?:\.[0-9]+)?")
_ENUMS = {"restart": ("always", "whenNotActive", "never"), "fill": ("freeze", "remove")}


def clock_seconds(text, *, signed=False):
    """Convert a single SVG clock value. Event and syncbase expressions are unknown."""
    if text == "indefinite":
        return math.inf
    sign = 1
    if signed and text.startswith(("+", "-")):
        sign = -1 if text[0] == "-" else 1
        text = text[1:].strip()
    if match := _CLOCK.fullmatch(text):
        amount = float(match[1])
        value = amount / 1000 if match[2] == "ms" else amount * {"min": 60, "h": 3600}.get(match[2], 1)
    elif _COLON_CLOCK.fullmatch(text):
        value = 0
        for part in text.split(":"):
            value = 60 * value + float(part)
    else:
        return None
    return sign * value if math.isfinite(value) else None


def _animation_end(attrs):
    """Bound simple SMIL clocks. Complex timing must not silently shorten a work."""
    if attrs.keys() & {"min", "max"}:
        return None
    begin = clock_seconds(attrs.get("begin", "0"), signed=True)
    end = clock_seconds(attrs.get("end", "indefinite"), signed=True)
    dur = clock_seconds(attrs.get("dur", "indefinite"))
    repeat = clock_seconds(attrs.get("repeatDur", "indefinite"))
    if None in (begin, end, dur, repeat) or not math.isfinite(begin) or min(dur, repeat) <= 0:
        return None
    count = attrs.get("repeatCount", "indefinite" if "repeatDur" in attrs else "1")
    if count == "indefinite":
        count = math.inf
    elif not NUMBER.fullmatch(count) or not 0 < (count := float(count)) < math.inf:
        return None
    return max(0.0, min(end, begin + min(dur * count, repeat)))


_MOTION = ANIMATIONS | {"animateColor", "set"}
_OBJECTS = 128
_FIELDS = 24
_KEYS = 64
_CHARS = 192
_SEQUENCE = 8192


@dataclass(slots=True)
class _Node:
    element: Element
    index: int
    parent: int | None
    owner: str | None
    order: int | None = None

    @property
    def name(self):
        return self.element.tag.removeprefix(f"{{{SVG}}}")


def _index(root, keys):
    # Intern the path one level at a time. Use global IDs, then same-role
    # sibling ordinals below a matched parent. A title inserted before a
    # shape can't renumber the shapes. Anonymous matches are only hints.
    nodes = {}
    occurrences = Counter()
    stack = [(root, None, None)]
    while stack:
        element, parent, owner = stack.pop()
        attrs = element.attrib
        identity = attrs.get("id") or attrs.get(f"{{{XML}}}id")
        if parent is None:
            role = (element.tag,)
        elif identity:
            role = (element.tag, identity)
        else:
            role = (parent, element.tag, attrs.get("attributeName"))
        slot = (role, occurrences[role])
        occurrences[role] += 1
        key = keys.setdefault(slot, len(keys))
        node = _Node(element, len(nodes), parent, identity or owner)
        if node.name in _MOTION:
            href = attrs.get("href", attrs.get(f"{{{XLINK}}}href"))
            node.owner = owner or identity
            if href is not None:
                node.owner = unquote(href[1:]) if href.startswith("#") else None
        nodes[key] = node
        stack.extend((child, key, node.owner) for child in reversed(element))
    return nodes


def _rank(nodes, other):
    # Compare paint order among matched siblings only. Insertions, removals
    # and reparenting have their own entries.
    ranks = Counter()
    for key, node in nodes.items():
        if key in other and other[key].parent == node.parent:
            node.order = ranks[node.parent]
            ranks[node.parent] += 1


def _fields(node):
    if node is None:
        return {}
    element = node.element
    fields = element.attrib.copy()
    if element.text and (element.text.strip() or node.name in ("text", "tspan", "textPath")):
        fields["#text"] = element.text
    if element.tail and element.tail.strip():
        fields["#tail"] = element.tail
    return fields


def _fractions(name, attrs, count):
    mode = attrs.get("calcMode", "paced" if name == "animateMotion" else "linear")
    if name == "set" or mode not in ("linear", "spline", "discrete"):
        return []
    if "keyTimes" in attrs:
        fractions = times_of(Attribute("keyTimes", attrs["keyTimes"], 0), mode)
        return fractions if not count or len(fractions) == count else []
    count = count or 2
    divisor = count if mode == "discrete" else max(1, count - 1)
    return [i / divisor for i in range(count)]


def _timing(node):
    """Only infer simple SMIL clocks. Give key instants in the first iteration."""
    if node is None:
        return None, [], []
    attrs = {k: v.strip() for k, v in node.element.items()}
    begin = clock_seconds(attrs.get("begin", "0"), signed=True)
    end = _animation_end(attrs)
    duration = clock_seconds(attrs.get("dur", "indefinite"))
    info = {
        "begin": begin if begin is not None and math.isfinite(begin) else None,
        "end": end if end is not None and math.isfinite(end) else None,
        "key_times": [],
    }
    # Avoid expanding a multi-megabyte sequence into millions of Python objects.
    if any(attrs.get(k, "").count(";") > _SEQUENCE for k in ("values", "keyTimes")):
        info["truncated"] = True
        return info, [], []
    values, times = [], []
    try:
        if "values" in attrs:
            values = parts(Attribute("values", attrs["values"], 0))
        if end is not None and math.isfinite(duration):
            for fraction in _fractions(node.name, attrs, len(values)):
                t = begin + duration * fraction
                times.append(t if math.isfinite(t) and 0 <= t <= end else None)
    except VelaError:
        # A raw SVG can have malformed sequences that the renderer ignores.
        pass
    keys = [t for t in times if t is not None]
    info["key_times"] = keys[:_KEYS]
    if len(keys) > _KEYS:
        info["truncated"] = True
    return info, values, times


def _changes(left, right):
    keys = {}
    a, b = _index(left, keys), _index(right, keys)
    del keys
    _rank(a, b)
    _rank(b, a)
    for key in chain(a, (k for k in b if k not in a)):
        old, new = a.get(key), b.get(key)
        before, after = _fields(old), _fields(new)
        if old and new:
            if old.parent != new.parent:
                before["#parent"] = a[old.parent].index if old.parent is not None else None
                after["#parent"] = b[new.parent].index if new.parent is not None else None
            elif old.order != new.order:
                before["#order"], after["#order"] = old.order, new.order
            elif before == after:
                continue
        yield old, new, before, after


def compare_svg(left: Element, right: Element) -> dict:
    """Find changed objects in document order, prioritizing SMIL changes."""
    motions, others = [], []
    count = 0
    for old, new, before, after in _changes(left, right):
        count += 1
        bucket = motions if (new or old).name in _MOTION else others
        if len(bucket) < _OBJECTS:
            bucket.append((old, new, before, after))

    truncated = count > _OBJECTS

    def clip(value):
        nonlocal truncated
        if isinstance(value, str) and len(value) > _CHARS:
            truncated = True
            digest = hashlib.sha256(value.encode()).hexdigest()[:12]
            return value[:_CHARS] + "…#" + digest
        return value

    changes = []
    for old, new, before, after in (motions + others)[:_OBJECTS]:
        node = new or old
        # A different parent can occupy the same preorder index in another SVG.
        fields = sorted(k for k in before.keys() | after.keys() if k == "#parent" or before.get(k) != after.get(k))
        truncated |= len(fields) > _FIELDS
        entry = {
            "kind": "added" if not old else "removed" if not new else "changed",
            "name": clip(node.name),
            "object_id": clip(node.owner),
            "before_index": old.index if old else None,
            "after_index": new.index if new else None,
            "attributes": {
                clip(k): {"before": clip(before.get(k)), "after": clip(after.get(k))}
                for k in fields[:_FIELDS]
            },
        }
        if node.name in _MOTION:
            previous, v1, t1 = _timing(old)
            current, v2, t2 = _timing(new)
            truncated |= any(info.get("truncated") for info in (previous, current) if info)
            updates = []
            if len(v1) == len(v2):
                for i, (x, y) in enumerate(zip(v1, v2)):
                    before_time = t1[i] if i < len(t1) else None
                    after_time = t2[i] if i < len(t2) else None
                    if x == y and before_time == after_time:
                        continue
                    if len(updates) == _KEYS:
                        truncated = True
                        break
                    updates.append({
                        "index": i,
                        "before": clip(x), "after": clip(y),
                        "before_time": before_time,
                        "after_time": after_time,
                    })
            attr = node.element.get("attributeName", "transform" if node.name == "animateMotion" else None)
            entry["animation"] = {
                "attribute": clip(attr),
                "before": previous,
                "after": current,
                "changed_keys": updates,
            }
        changes.append(entry)
    return {"changes": changes, "count": count, "truncated": truncated}
