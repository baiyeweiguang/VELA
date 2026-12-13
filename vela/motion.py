"""Freeze typed animation fields and sample callbacks in the active VM."""

from __future__ import annotations

import math
import re
from dataclasses import dataclass

from .model import SVG, Attribute, VelaError
from .structure import SIGNATURES, element
from .svg_checks import ANIMATIONS, key_error, times_of, timing_attribute, validate
from .values import decimal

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


def timeline(vm, fields, env):
    samples = 48
    times = None
    defaults = []
    seen = set()
    for key, value, at in vm.fields(fields, env):
        if key is None or key.value not in TIMING | {"samples", "keyTimes"}:
            raise VelaError(at, "!timeline 需要具名时间参数、samples 或 keyTimes", "E_TIMELINE")
        name = key.value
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


def sequence(vm, name, items, size, at):
    """Consume values immediately. A callback may reuse a mutable result vector."""
    if not size:
        raise VelaError(at, f"{name} 不能是空序列", "E_SVG_VALUE")

    def atom(v):
        if isinstance(v, float) and math.isfinite(v):
            return decimal(v)
        if isinstance(v, str) and v.strip() and ";" not in v:
            return v
        raise VelaError(at, f"{name} 需要有限数值或不含分号的非空字符串", "E_SVG_VALUE")

    index = 0

    def pieces():
        nonlocal index
        iterator = iter(items)
        for index in range(size):
            v = next(iterator)
            if index:
                yield " " if name == "points" else ";"
            if not isinstance(v, list):
                yield atom(v)
                continue
            if not v or name in ("keyTimes", "keyPoints") or (name == "points" and len(v) != 2):
                raise VelaError(at, f"{name} 向量维数错误", "E_SVG_VALUE")
            for j, x in enumerate(v):
                if j:
                    yield " "
                yield atom(x)

    try:
        return vm.build_string(pieces(), at)
    except VelaError as exc:
        # This covers both the callback and the output budget charged by the consumer.
        if name == "values":
            key_error(exc, index, size)
        else:
            exc.details["index"] = index
        exc.details["attribute"] = name
        raise


def sampled(vm, node, fn, at, clock):
    attrs = {a.name: a for a in node.attributes}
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
        for i, t in enumerate(times):
            yield vm.call(fn, [t, float(i)], at)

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
    callback = None
    for key, value, at in vm.fields(fields, env):
        if vm.version == "0.3" and (isinstance(value, list) or vm.is_callable(value)):
            signature = SIGNATURES.get(local, ())
            name = key.value if key else signature[len(args)] if len(args) < len(signature) else ""
            if (
                local in ANIMATIONS
                and name in SEQUENCES
                or (local in ("polyline", "polygon") and name == "points")
            ):
                if isinstance(value, list):
                    value = sequence(vm, name, value, len(value), at)
                elif name == "values":
                    if not sink.timeline:
                        raise VelaError(at, "函数形式的 values 需要 !timeline", "E_TIMELINE")
                    callback = value, at
                    value = ""
                typed = True
        token = vm.svg_value(value, at)
        if key is None:
            args.append(token)
        else:
            named.append((key, token))
    node, scope = element(tag, args, named, sink.lexical)
    if node.namespace != SVG:
        if typed:
            raise tag.error("数组和动画回调仅用于 SVG 命名空间", "E_SVG_VALUE")
        return node, scope
    if sink.timeline and (local in ANIMATIONS or local == "set"):
        names = {a.name for a in node.attributes}
        node.attributes.extend(a for a in sink.timeline.defaults if a.name not in names)
    if callback:
        for i, a in enumerate(node.attributes):
            if a.name == "values":
                node.attributes[i] = sampled(vm, node, *callback, sink.timeline)
                break
    if typed or vm.strict_svg:
        validate(vm, node)
    return node, scope
