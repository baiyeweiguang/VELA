"""Freeze typed animation fields and sample callbacks in the active VM."""

from __future__ import annotations

import re
from dataclasses import dataclass
from decimal import Decimal
from fractions import Fraction

from ..common.errors import VelaError
from ..common.time_marks import time_marks
from ..vm.values import decimal
from .arrays import array_value, sequence
from .checks import (
    ANIMATIONS,
    TRANSFORM_FIELDS,
    times_of,
    timing_attribute,
    validate,
)
from .matrix import Matrix, matrix2d
from .model import SVG, Attribute
from .structure import SIGNATURES, element
from .transform_motion import sample_transform

SEQUENCES = {"values", "keyTimes", "keySplines", "keyPoints"}
TIMING = {"begin", "dur", "repeatCount", "repeatDur", "fill", "end", "restart"}


@dataclass(frozen=True)
class Timeline:
    samples: int
    defaults: tuple[Attribute, ...]
    times: tuple[float, ...] | None = None


def key_times(vm, value, at):
    """Freeze one function/scene sampling clock before evaluating the next field."""
    if isinstance(value, list):
        size = len(value)
    elif isinstance(value, str):
        size = value.count(";") + int(not value.rstrip().endswith(";"))
    else:
        raise VelaError(at, "keyTimes 需要数组或分号分隔的字符串", "E_TIMELINE")
    if not 2 <= size <= 2049:
        raise VelaError(at, "keyTimes 需要 2 至 2049 个时间点", "E_TIMELINE")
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
    times = tuple(float((Fraction(str(t)) - start) / duration) for t in marks)
    begin = format(Decimal(decimal(marks[0])), "f")
    dur = format(Decimal(decimal(float(duration))), "f")
    return begin, dur, times


def timeline(vm, fields, env):
    samples = 48
    times = None
    defaults = []
    seen = set()
    marked = False
    for key, value, at in vm.fields(fields, env):
        if key is None:
            if marked:
                raise VelaError(at, "!timeline 只接受一组时间标记", "E_TIMELINE")
            begin, dur, times = visual_clock(time_marks(vm, value, at, "E_TIMELINE"))
            for name, text in (("begin", begin), ("dur", dur)):
                defaults.append(Attribute(name, vm.svg_value(text, at).value, at))
            marked = True
            continue
        if key.value not in TIMING | {"samples", "keyTimes"}:
            raise VelaError(at, "!timeline 需要具名时间参数、samples 或 keyTimes", "E_TIMELINE")
        name = key.value
        if marked and name in ("begin", "dur", "samples", "keyTimes"):
            raise VelaError(at, f"时间标记不能与 {name} 同用", "E_TIMELINE")
        if name in seen:
            raise VelaError(at, f"!timeline 重复参数 {name}", "E_DUP_ATTR")
        seen.add(name)
        if name == "keyTimes":
            times = key_times(vm, value, at)
            continue
        s = vm.svg_value(value, at).value
        if name == "samples":
            if not re.fullmatch("[0-9]{1,4}", s) or not 1 <= int(s) <= 2048:
                raise VelaError(at, "samples 需要 1 至 2048 的整数", "E_TIMELINE")
            samples = int(s)
            continue
        attr = Attribute(name, s, at)
        timing_attribute(attr, "E_TIMELINE")
        defaults.append(attr)
    return Timeline(len(times) - 1 if times else samples, tuple(defaults), times)


def sampled(vm, node, fn, at, clock):
    attrs = {a.name: a for a in node.attributes}
    shared_clock = clock if "keyTimes" not in attrs else None
    mode = attrs["calcMode"].value.strip() if "calcMode" in attrs else "linear"
    if mode not in ("linear", "spline", "discrete", "paced"):
        raise VelaError(attrs["calcMode"].offset, "无效的插值模式", "E_SVG_ANIMATION")
    if mode == "paced":
        raise VelaError(at, "函数采样需要按时间插值，不能使用 paced", "E_TIMELINE")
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
        call = vm.bind_callback(fn, at, size)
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
    args, named = [], []
    typed = False
    callback = transform_fn = motion = kernel_shape = None
    for key, value, at in vm.fields(fields, env):
        if isinstance(value, (list, Matrix)) or vm.is_callable(value):
            signature = SIGNATURES.get(local, ())
            name = key.value if key else signature[len(args)] if len(args) < len(signature) else ""
            if (
                local in ANIMATIONS
                and name in SEQUENCES
                or (local in ("polyline", "polygon") and name == "points")
            ):
                if isinstance(value, list):
                    value = sequence(vm, name, value, len(value), at)
                elif name == "values" and vm.is_callable(value):
                    if not sink.timeline:
                        raise VelaError(at, "函数形式的 values 需要 !timeline", "E_TIMELINE")
                    callback = value, at
                    value = ""
                typed = True
            elif isinstance(value, list):
                data = array_value(vm, local, name, value, at)
                if data is not None:
                    if name == "kernelMatrix" and isinstance(value[0], list):
                        kernel_shape = len(value[0]), len(value)
                    value, typed = data, True
            elif name in TRANSFORM_FIELDS and isinstance(value, Matrix):
                try:
                    value = matrix2d(value).svg()
                except ValueError as exc:
                    raise VelaError(at, str(exc), "E_SVG_VALUE") from None
                typed = True
            elif name == "transform" and vm.is_callable(value):
                if not sink.timeline:
                    raise VelaError(at, "函数形式的 transform 需要 !timeline", "E_TIMELINE")
                transform_fn = value, at
                value, typed = "", True
        token = vm.svg_value(value, at)
        if key is None:
            args.append(token)
        else:
            named.append((key, token))
    node, scope = element(tag, args, named, sink.lexical)
    if node.namespace != SVG:
        if typed:
            raise tag.error("数组、矩阵和动画回调仅用于 SVG 命名空间", "E_SVG_VALUE")
        return node, scope, motion
    if sink.timeline and (local in ANIMATIONS or local == "set"):
        names = {a.name for a in node.attributes}
        node.attributes.extend(a for a in sink.timeline.defaults if a.name not in names)
    if callback:
        for i, a in enumerate(node.attributes):
            if a.name == "values":
                node.attributes[i] = sampled(vm, node, *callback, sink.timeline)
                break
    if transform_fn:
        fn, at = transform_fn
        frames, children, tracks = sample_transform(vm, fn, at, sink.timeline, node)
        motion = sink.timeline, frames, tracks
        for i, attr in enumerate(node.attributes):
            if attr.name == "transform":
                base = vm.svg_value(frames[0].svg(), at)
                node.attributes[i] = Attribute("transform", base.value, at)
                break
        for child in children:
            validate(vm, child, parent=node)
        node.children.extend(children)
    if typed or vm.strict_svg:
        validate(vm, node, kernel_shape=kernel_shape, parent=sink.parent)
    return node, scope, motion
