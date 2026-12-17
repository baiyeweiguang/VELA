"""Freeze typed animation fields and sample callbacks in the active VM."""

from __future__ import annotations

import re
from dataclasses import dataclass
from decimal import Decimal
from fractions import Fraction

from ..common.errors import VelaError
from ..common.time_marks import time_marks
from ..provenance import Drawing
from ..syntax.lexer import Token
from ..vm.values import decimal
from .arrays import accepts_array, array_value, sequence
from .checks import (
    ANIMATIONS,
    TRANSFORM_FIELDS,
    animation_mode,
    times_of,
    timing_attribute,
    validate,
)
from .matrix import Matrix, matrix2d
from .model import SVG, XLINK, Attribute
from .structure import SIGNATURES, element
from .transform_motion import sample_transform

SEQUENCES = {"values", "keyTimes", "keySplines", "keyPoints"}
TIMING = {"begin", "dur", "repeatCount", "repeatDur", "fill", "end", "restart"}


@dataclass(frozen=True)
class Timeline:
    samples: int
    defaults: tuple[Attribute, ...]
    times: tuple[float, ...] | None = None
    ratios: tuple[Fraction, ...] | None = None


def key_times(vm, value, at):
    """Validate the final sampling clock, using its captured value."""
    if isinstance(value, list):
        size = len(value)
    elif isinstance(value, str):
        size = value.count(";") + int(not value.rstrip().endswith(";"))
    else:
        raise VelaError(at, "keyTimes must be an array or a semicolon-separated string", "E_TIMELINE")
    if not 2 <= size <= 2049:
        raise VelaError(at, "keyTimes must contain 2 to 2049 time points", "E_TIMELINE")
    vm.capacity(size, at, size)
    if isinstance(value, list):
        value = sequence(vm, "keyTimes", value, size, at)
    text = vm.svg_value(value, at).value
    return tuple(times_of(Attribute("keyTimes", text, at), "linear"))


def visual_clock(marks):
    # As in frame_at, use the decimal instants before subtracting.
    # SMIL clock values (unlike keyTimes) do not accept exponents.
    start = Fraction(str(marks[0]))
    duration = Fraction(str(marks[-1])) - start
    ratios = tuple((Fraction(str(t)) - start) / duration for t in marks)
    begin = format(Decimal(decimal(marks[0])), "f")
    dur = format(Decimal(decimal(float(duration))), "f")
    return begin, dur, ratios


def timeline(vm, fields, env):
    def capture(name, value, at):
        if name not in TIMING and name not in ("samples", "keyTimes"):
            raise VelaError(at, "!timeline expects named timing attributes, samples or keyTimes", "E_TIMELINE")
        return value if name == "keyTimes" else vm.svg_value(value, at).value

    samples = 48
    times = None
    defaults = {}
    ratios = None
    for key, value, at in vm.fields(fields, env, capture=capture):
        if key is None:
            if ratios is not None:
                raise VelaError(at, "!timeline accepts only one set of time marks", "E_TIMELINE")
            marks = time_marks(vm, value, at, "E_TIMELINE")
            vm.charge(at, len(marks), 192 * len(marks))
            begin, dur, ratios = visual_clock(marks)
            times = tuple(map(float, ratios))
            for name, text in (("begin", begin), ("dur", dur)):
                defaults[name] = Attribute(name, vm.svg_value(text, at).value, at)
            continue
        name = key.value
        if ratios is not None and name in ("begin", "dur", "samples", "keyTimes"):
            raise VelaError(at, f"Time marks cannot be combined with {name}", "E_TIMELINE")
        if name == "keyTimes":
            times = key_times(vm, value, at)
            continue
        if name == "samples":
            if not re.fullmatch("[0-9]{1,4}", value) or not 1 <= int(value) <= 2048:
                raise VelaError(at, "samples must be an integer from 1 to 2048", "E_TIMELINE")
            samples = int(value)
            continue
        attr = Attribute(name, value, at)
        timing_attribute(attr, "E_TIMELINE")
        defaults[name] = attr
    return Timeline(len(times) - 1 if times else samples, tuple(defaults.values()), times, ratios)


def sampled(vm, node, fn, at, clock):
    attrs = {a.name: a for a in node.attributes}
    shared_clock = clock if "keyTimes" not in attrs else None
    mode = attrs["calcMode"].value.strip() if "calcMode" in attrs else "linear"
    if mode not in ("linear", "spline", "discrete", "paced"):
        raise VelaError(attrs["calcMode"].offset, "Invalid interpolation mode", "E_SVG_ANIMATION")
    if mode == "paced":
        raise VelaError(at, "Function sampling requires time-based interpolation. The paced mode is unsupported", "E_TIMELINE")
    if node.local == "animateMotion" and "calcMode" not in attrs:
        # SVG animateMotion otherwise uses arc length rather than the function clock.
        node.attributes.append(Attribute("calcMode", "linear", at))
    if "keyTimes" in attrs:
        table = attrs["keyTimes"]
        size = table.value.count(";") + int(not table.value.rstrip().endswith(";"))
        vm.capacity(size, table.offset, size)
        times = times_of(table, mode)
    elif clock.times is not None:
        times = clock.times
        size = len(times)
        node.attributes.append(Attribute("keyTimes", vm.join(times, ";", at), at))
    else:
        size = clock.samples + 1
        vm.capacity(size, at, size)
        times = [i / clock.samples for i in range(size)]
        if mode == "discrete":
            # SMIL's implicit discrete clock divides by the key count, not by N.
            node.attributes.append(Attribute("keyTimes", vm.join(times, ";", at), at))

    def generate():
        call = vm.bind_motion(fn, at, size, shared_clock)
        for i, t in enumerate(times):
            with vm.sampling_at(t, i, shared_clock):
                value = call([t, float(i)])
            yield value

    try:
        data = sequence(vm, "values", generate(), size, at)
    except VelaError as exc:
        if "keyframe" in exc.details:
            exc.details["keyframe_time"] = times[exc.details["keyframe"]]
        raise
    vm.svg_value(data, at)
    return Attribute("values", data, at)


def make_element(vm, tag, fields, env, sink):
    local = tag.value.split(":")[-1]
    signature = SIGNATURES.get(local, ())
    embedded = None

    def is_sequence(name):
        return (local in ANIMATIONS and name in SEQUENCES
                or local in ("polyline", "polygon") and name == "points")

    def capture(name, value, at):
        nonlocal embedded
        # Enforce insertion types now. Array shape, ranges and callback clocks
        # depend on the final fields and are checked after merging.
        if isinstance(value, bytes) and local in ("image", "feImage") and name.split(":")[-1] == "href":
            from ..image import data_uri

            if embedded is None:
                embedded = set()
            embedded.add(name)
            return Token("string", data_uri(vm, value, at), at)
        if isinstance(value, list) and (is_sequence(name) or accepts_array(local, name)):
            return value
        if isinstance(value, Matrix) and name in TRANSFORM_FIELDS:
            return value
        if (name == "transform" or name == "values" and local in ANIMATIONS) and vm.is_callable(value):
            return value
        return vm.svg_value(value, at)

    args, named = [], []
    typed = False
    value_count = None
    callbacks = {}
    motion = kernel_shape = None
    drawing = Drawing(sink.trace)
    for key, value, at in vm.fields(fields, env, capture=capture, drawing=drawing, signature=signature):
        if key is None:
            name = signature[len(args)] if len(args) < len(signature) else ""
            value = capture(name, value, at)
        else:
            name = key.value
        if isinstance(value, Token):
            token = value
        else:
            typed = True
            if isinstance(value, list):
                if is_sequence(name):
                    if name == "values":
                        value_count = len(value)
                    data = sequence(vm, name, value, len(value), at)
                else:
                    data = array_value(vm, local, name, value, at)
                    if name == "kernelMatrix" and isinstance(value[0], list):
                        kernel_shape = len(value[0]), len(value)
            elif isinstance(value, Matrix):
                try:
                    data = matrix2d(value).svg()
                except ValueError as exc:
                    raise VelaError(at, str(exc), "E_SVG_VALUE") from None
            else:
                callbacks[name] = value, at
                data = ""
            token = vm.svg_value(data, at)
        if key is None:
            args.append(token)
        else:
            named.append((key, token))
    node, scope = element(tag, args, named, sink.lexical)
    if embedded:
        for attr in node.attributes:
            if attr.name in embedded and (node.namespace != SVG or attr.namespace not in ("", XLINK)):
                raise VelaError(attr.offset, "Image Bytes require SVG href or xlink:href", "E_SVG_VALUE")
    node.drawing = drawing
    if node.namespace != SVG:
        if typed:
            raise tag.error("Arrays, matrices and animation callbacks are only valid in the SVG namespace", "E_SVG_VALUE")
        return node, scope, motion
    if sink.timeline and (local in ANIMATIONS or local == "set"):
        attrs = {a.name: a for a in node.attributes}
        node.attributes.extend(a for a in sink.timeline.defaults if a.name not in attrs)
        times = sink.timeline.times
        if (times is not None and value_count == len(times) and "keyTimes" not in attrs
                and animation_mode(local, attrs) != "paced"):
            at = attrs["values"].offset
            node.attributes.append(Attribute("keyTimes", vm.join(times, ";", at), at))
    if callbacks:
        for i, attr in enumerate(node.attributes):
            if attr.name not in callbacks:
                continue
            fn, at = callbacks[attr.name]
            if not sink.timeline:
                raise VelaError(at, f"A {attr.name} callback requires !timeline", "E_TIMELINE")
            if attr.name == "values":
                node.attributes[i] = sampled(vm, node, fn, at, sink.timeline)
                continue
            frames, children, tracks = sample_transform(vm, fn, at, sink.timeline, node)
            motion = sink.timeline, frames, tracks
            base = vm.svg_value(frames[0].svg(), at)
            node.attributes[i] = Attribute("transform", base.value, at)
            for child in children:
                validate(vm, child, parent=node)
            node.children.extend(children)
    if typed or vm.strict_svg:
        validate(vm, node, kernel_shape=kernel_shape, parent=sink.parent)
    return node, scope, motion
