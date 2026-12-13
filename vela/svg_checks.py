"""Static checks for SVG geometry and SMIL. No browser or CSS evaluation."""

from __future__ import annotations

import math
import re

from .model import SVG, Element, VelaError

ANIMATIONS = {"animate", "animateMotion", "animateTransform"}
NUMBER = re.compile(r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?")
SPACE = re.compile(r"[ \t\n\r]*")
ARGS = {
    "M": "x y",
    "L": "x y",
    "H": "x",
    "V": "y",
    "C": "x1 y1 x2 y2 x y",
    "S": "x2 y2 x y",
    "Q": "x1 y1 x y",
    "T": "x y",
    "A": "rx ry angle large-arc-flag sweep-flag x y",
}
TRANSFORMS = {
    "translate": (1, 2),
    "scale": (1, 2),
    "rotate": (1, 3),
    "skewX": (1,),
    "skewY": (1,),
    "matrix": (6,),
}
LENGTHS = {
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x1",
    "x2",
    "y1",
    "y2",
    "width",
    "height",
    "stroke-width",
    "stroke-dashoffset",
    "opacity",
    "fill-opacity",
    "stroke-opacity",
}
LENGTH = re.compile(
    NUMBER.pattern + r"(?:%|px|pt|em|ex|rem|ch|cm|mm|in|pc|Q|vw|vh|vmin|vmax)?", re.IGNORECASE
)


def problem(attr, reason, code="E_SVG_VALUE", **details):
    error = VelaError(attr.offset, f"{attr.name} {reason}", code)
    error.details.update(attribute=attr.name, **details)
    return error


def path_signature(data, attr):
    """Stream all path commands, including implicit repeats and packed arc flags."""
    i = SPACE.match(data).end()
    subpath = segment = 0
    cmd = ""
    result = bytearray()

    def fail(reason, coordinate=None):
        part = data[max(0, i - 10) : i + 15]
        raise problem(
            attr,
            f"路径第 {subpath} 个子路径，第 {segment} 段 {coordinate or ''}"
            f" {reason}，字符 {i + 1} 附近 {part!r}",
            "E_SVG_PATH",
            subpath=subpath,
            segment=segment,
            coordinate=coordinate,
            value_offset=i,
        )

    if data[i : i + 4] == "none" and not data[i + 4 :].strip():
        return result
    while i < len(data):
        fresh = data[i] in "MmLlHhVvCcSsQqTtAaZz"
        if fresh:
            cmd = data[i].upper()
            i = SPACE.match(data, i + 1).end()
        if not cmd or not subpath and cmd != "M":
            fail("需要移动命令 M 或 m")
        if cmd == "M":
            subpath += 1
            segment = 0
        segment += 1
        result.append(ord(cmd))
        if cmd == "Z":
            cmd = ""
            continue
        for name in ARGS[cmd].split():
            if not fresh and data.startswith(",", i):
                i = SPACE.match(data, i + 1).end()
            fresh = False
            if name.endswith("flag"):
                if i >= len(data) or data[i] not in "01":
                    fail("应为 0 或 1", name)
                i += 1
            else:
                match = NUMBER.match(data, i)
                if not match or not math.isfinite(float(match[0])):
                    fail("需要有限数值", name)
                i = match.end()
            i = SPACE.match(data, i).end()
        if cmd == "M":
            cmd = "L"
    return result


def numbers(text, attr, sizes=()):
    out = []
    i = SPACE.match(text).end()
    while i < len(text):
        match = NUMBER.match(text, i)
        if not match or not math.isfinite(value := float(match[0])):
            raise problem(attr, f"字符 {i + 1} 需要有限数值", value_offset=i)
        out.append(value)
        i = SPACE.match(text, match.end()).end()
        if text.startswith(",", i):
            i = SPACE.match(text, i + 1).end()
            if i == len(text):
                raise problem(attr, "末尾多余逗号")
        elif i < len(text) and i == match.end():
            raise problem(attr, "数字之间需要空白或逗号")
    if sizes and len(out) not in sizes:
        raise problem(attr, f"需要 {' 或 '.join(map(str, sizes))} 个数，实际 {len(out)} 个")
    return out


def transform(text, attr):
    pos = 0
    while pos < len(text):
        match = _FUNCTION.match(text, pos)
        if not match or match[1] not in TRANSFORMS:
            raise problem(attr, f"字符 {pos + 1} 需要合法的 SVG 变换")
        numbers(match[2], attr, TRANSFORMS[match[1]])
        pos = match.end()
        if text.startswith(",", pos):
            pos = SPACE.match(text, pos + 1).end()
            if pos == len(text):
                raise problem(attr, "末尾多余逗号")


_FUNCTION = re.compile(r"([A-Za-z]+)\s*\(([^()]*)\)\s*")


def geometry(key, text, attr, tag):
    text = text.strip()
    if (
        key == "d"
        and tag in ("path", "animate", "set", "glyph", "missing-glyph")
        or (key == "path" and tag in ("animateMotion", "textPath"))
    ):
        if not text and tag in ("animate", "set"):
            raise problem(attr, "动画路径不能为空", "E_SVG_PATH")
        return path_signature(text, attr)
    if key == "points" and tag in ("polygon", "polyline", "animate", "set"):
        count = len(numbers(text, attr))
        if count % 2:
            raise problem(attr, "points 需要成对的 x y 坐标")
        return count
    elif key == "viewBox":
        if min(numbers(text, attr, (4,))[2:]) < 0:
            raise problem(attr, "viewBox 宽高不能为负")
    elif key == "transform" and text != "none" and not text.startswith("var("):
        transform(text, attr)
    elif (
        key in LENGTHS
        or key in ("x", "y")
        and tag
        in (
            "rect",
            "svg",
            "image",
            "use",
            "pattern",
            "foreignObject",
            "mask",
            "filter",
            "animate",
            "set",
        )
    ):
        if text in ("inherit", "initial", "unset", "revert", "auto") or text.startswith(
            ("var(", "calc(", "min(", "max(", "clamp(")
        ):
            return
        if not LENGTH.fullmatch(text) or not math.isfinite(value := float(NUMBER.match(text)[0])):
            raise problem(attr, f"{key} 需要有限数值或长度")
        if key in ("width", "height", "r", "rx", "ry", "stroke-width") and value < 0:
            raise problem(attr, f"{key} 不能为负")


def parts(attr):
    fields = attr.value.split(";")
    if fields and not fields[-1].strip():
        fields.pop()
    if not fields or any(not p.strip() for p in fields):
        raise problem(attr, "序列中存在空项", "E_SVG_ANIMATION")
    return fields


def times_of(attr, mode):
    values = []
    for i, text in enumerate(parts(attr)):
        text = text.strip()
        if not NUMBER.fullmatch(text) or not 0 <= (t := float(text)) <= 1:
            raise problem(attr, f"第 {i + 1} 项应在 [0,1] 内", "E_SVG_ANIMATION")
        if not values and t != 0 or values and t < values[-1]:
            raise problem(attr, "必须从 0 开始且非递减", "E_SVG_ANIMATION")
        values.append(t)
    if mode in ("linear", "spline") and len(values) > 1 and values[-1] != 1:
        raise problem(attr, "线性或样条动画必须以 1 结束", "E_SVG_ANIMATION")
    return values


def key_error(exc, i, count):
    exc.frame = i
    exc.details.update(keyframe=i, keyframe_count=count)
    exc.args = (f"关键帧 {i + 1}/{count}，{exc}",)


# SVG clock values include minutes, hours and the two colon-separated formats.
_CLOCK = re.compile(r"([0-9]+(?:\.[0-9]*)?|\.[0-9]+)\s*(?:ms|s|min|h)?")
_COLON_CLOCK = re.compile(r"(?:[0-9]{2,}:)?[0-5][0-9]:[0-5][0-9](?:\.[0-9]+)?")
_ENUMS = {"restart": ("always", "whenNotActive", "never"), "fill": ("freeze", "remove")}


def timing_attribute(attr, code="E_SVG_ANIMATION"):
    key, text = attr.name, attr.value.strip()
    if key in _ENUMS and text not in _ENUMS[key]:
        raise problem(attr, "应为 " + " 或 ".join(_ENUMS[key]), code)
    if text == "indefinite":
        return
    if key == "repeatCount" and (not NUMBER.fullmatch(text) or not 0 < float(text) < math.inf):
        raise problem(attr, "需要正数或 indefinite", code)
    if key in ("dur", "repeatDur"):
        if key == "dur" and text == "media":
            return
        if (match := _CLOCK.fullmatch(text)) and 0 < float(match[1]) < math.inf:
            return
        if _COLON_CLOCK.fullmatch(text) and any(c in "123456789" for c in text):
            return
        raise problem(attr, "需要正的 SVG 时长或 indefinite", code)


def animation(node, attrs):
    def value(k, default=""):
        return attrs[k].value.strip() if k in attrs else default

    for attr in attrs.values():
        timing_attribute(attr)
    tag = node.local
    motion = tag == "animateMotion"
    key = value("attributeName")
    mode = value("calcMode", "paced" if motion else "linear")
    if not motion and not key:
        raise VelaError(node.offset, "动画需要 attributeName", "E_SVG_ANIMATION")
    if mode not in ("discrete", "linear", "paced", "spline"):
        raise problem(attrs["calcMode"], "无效的插值模式", "E_SVG_ANIMATION")
    kind = value("type", "translate")
    if tag == "animateTransform" and (kind not in TRANSFORMS or kind == "matrix"):
        raise problem(attrs["type"], "未知的 animateTransform 类型", "E_SVG_ANIMATION")
    times = times_of(attrs["keyTimes"], mode) if "keyTimes" in attrs else None
    frames = parts(attrs["values"]) if "values" in attrs else None
    n = len(frames) if frames else 2
    if "keyPoints" in attrs:
        if not motion:
            raise problem(attrs["keyPoints"], "仅适用于 animateMotion", "E_SVG_ANIMATION")
        sequence = parts(attrs["keyPoints"])
        if (
            times is None
            or len(sequence) != len(times)
            or any(not NUMBER.fullmatch(p.strip()) or not 0 <= float(p) <= 1 for p in sequence)
        ):
            raise problem(
                attrs["keyPoints"], "应与 keyTimes 等长，数值在 [0,1] 内", "E_SVG_ANIMATION"
            )
        n = len(sequence)
    if times is not None and mode != "paced" and len(times) != n:
        raise problem(attrs["keyTimes"], f"共 {len(times)} 项，关键帧有 {n} 项", "E_SVG_ANIMATION")
    if mode == "spline":
        if "keySplines" not in attrs or len(splines := parts(attrs["keySplines"])) != n - 1:
            raise problem(
                attrs.get("keySplines", attrs["calcMode"]),
                f"需要 {n - 1} 组 keySplines",
                "E_SVG_ANIMATION",
            )
        for s in splines:
            if any(not 0 <= v <= 1 for v in numbers(s, attrs["keySplines"], (4,))):
                raise problem(attrs["keySplines"], "控制点应在 [0,1] 内", "E_SVG_ANIMATION")

    items = (
        ((attrs["values"], s) for s in frames)
        if frames
        else ((attrs[k], attrs[k].value) for k in ("from", "to", "by") if k in attrs)
    )
    previous = None
    for i, (attr, text) in enumerate(items):
        try:
            if tag == "animateTransform":
                numbers(text, attr, TRANSFORMS[kind])
            elif motion:
                numbers(text, attr, (2,))
            else:
                signature = geometry(key, text, attr, tag)
                if (
                    key in ("d", "points")
                    and previous is not None
                    and mode != "discrete"
                    and previous != signature
                    # An instantaneous cut between linear runs does not interpolate.
                    and (not times or i >= len(times) or times[i] != times[i - 1])
                ):
                    raise problem(
                        attr,
                        (
                            "相邻 d 的命令序列不同，请使用离散动画或统一路径结构"
                            if key == "d"
                            else "相邻 points 的点数不同，请使用离散动画或统一点数"
                        ),
                        "E_SVG_ANIMATION",
                    )
                previous = signature
        except VelaError as exc:
            if frames:
                key_error(exc, i, len(frames))
            raise


def validate(vm, node):
    if node.namespace != SVG:
        return
    attrs = {a.name: a for a in node.attributes if not a.namespace}
    cost = sum(len(a.value) for a in attrs.values())
    vm.charge(node.offset, 1 + cost // 8, cost * 4)
    for key, attr in attrs.items():
        geometry(key, attr.value, attr, node.local)
    if node.local in ANIMATIONS or node.local == "set":
        animation(node, attrs)


def validate_tree(vm, nodes):
    stack = list(nodes)
    while stack:
        node = stack.pop()
        if isinstance(node, Element):
            try:
                validate(vm, node)
            except VelaError as exc:
                exc.stack = vm.origins.get(id(node), ())
                exc.origin = node.name, node.offset
                raise
            stack.extend(reversed(node.children))
