"""Static checks for SVG geometry and SMIL. No browser or CSS evaluation."""

from __future__ import annotations

import math
import re

from ..common.errors import VelaError
from .model import SVG, XLINK, Element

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
TRANSFORM_FIELDS = {"transform", "gradientTransform", "patternTransform"}
TEXT_LENGTHS = {"x", "y", "dx", "dy"}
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
    rf"({NUMBER.pattern})(?:%|px|pt|cm|mm|in|pc|Q|r?(?:em|ex|ch|cap|ic|lh)"
    r"|(?:[sld]?v|cq)(?:w|h|i|b|min|max))?",
    re.IGNORECASE,
)
CSS_KEYWORDS = {"inherit", "initial", "unset", "revert", "revert-layer"}
CSS_LENGTH_FUNCTION = re.compile(r"\b(?:var|calc|min|max|clamp|env|attr)\(", re.IGNORECASE)


def problem(attr, reason, code="E_SVG_VALUE", **details):
    error = VelaError(attr.offset, f"{attr.name} {reason}", code)
    error.details.update(attribute=attr.name, **details)
    return error


def path_commands(data, attr):
    """Stream all path commands, including implicit repeats and packed arc flags."""
    i = SPACE.match(data).end()
    subpath = segment = 0
    cmd = ""
    relative = False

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
        return
    while i < len(data):
        fresh = data[i] in "MmLlHhVvCcSsQqTtAaZz"
        if fresh:
            cmd = data[i].upper()
            relative = data[i].islower()
            i = SPACE.match(data, i + 1).end()
        if not cmd or not subpath and cmd != "M":
            fail("需要移动命令 M 或 m")
        if cmd == "M":
            subpath += 1
            segment = 0
        segment += 1
        args = []
        if cmd == "Z":
            yield cmd, relative, args
            cmd = ""
            continue
        for name in ARGS[cmd].split():
            if not fresh and data.startswith(",", i):
                i = SPACE.match(data, i + 1).end()
            fresh = False
            if name.endswith("flag"):
                if i >= len(data) or data[i] not in "01":
                    fail("应为 0 或 1", name)
                args.append(int(data[i]))
                i += 1
            else:
                match = NUMBER.match(data, i)
                if not match or not math.isfinite(value := float(match[0])):
                    fail("需要有限数值", name)
                args.append(value)
                i = match.end()
            i = SPACE.match(data, i).end()
        yield cmd, relative, args
        if cmd == "M":
            cmd = "L"


def path_signature(data, attr):
    return bytearray(ord(cmd) for cmd, _, _ in path_commands(data, attr))


def numbers(text, attr, sizes=(), *, lengths=False, points=False):
    out = []
    i = SPACE.match(text).end()
    pattern = LENGTH if lengths else NUMBER
    limit = max(sizes) if sizes else None
    while i < len(text):
        if limit is not None and len(out) == limit:
            raise problem(attr, f"最多允许 {limit} 个数", value_offset=i)
        match = pattern.match(text, i)
        if not match or not math.isfinite(value := float(match[1 if lengths else 0])):
            raise problem(attr, f"字符 {i + 1} 需要有限数值", value_offset=i)
        end = match.end()
        out.append(value)
        i = SPACE.match(text, end).end()
        if text.startswith(",", i):
            i = SPACE.match(text, i + 1).end()
            if i == len(text):
                raise problem(attr, "末尾多余逗号")
        elif i < len(text) and i == end and not (points and text[i] in "+-"):
            raise problem(attr, "数字之间需要空白或逗号")
    if sizes and len(out) not in sizes:
        raise problem(attr, f"需要 {' 或 '.join(map(str, sizes))} 个数，实际 {len(out)} 个")
    return out


_FUNCTION = re.compile(r"([A-Za-z][A-Za-z0-9]*)\s*\(([^()]*)\)\s*")


def transform_commands(text, attr):
    text = text.strip()
    if text == "none":
        return
    pos = 0
    while pos < len(text):
        match = _FUNCTION.match(text, pos)
        if not match:
            raise problem(attr, f"字符 {pos + 1} 需要合法的 SVG 变换")
        name, args = match.groups()
        sizes = TRANSFORMS.get(name)
        if not sizes:
            raise problem(attr, f"字符 {pos + 1} 不支持的变换 {name[:32]}")
        yield name, tuple(numbers(args, attr, sizes))
        pos = match.end()
        if text.startswith(",", pos):
            pos = SPACE.match(text, pos + 1).end()
            if pos == len(text):
                raise problem(attr, "末尾多余逗号")


def transform(text, attr):
    for _ in transform_commands(text, attr):
        pass


def geometry(key, text, attr, tag, target=None):
    text = text.strip()
    # A referenced animation may point forward to a text element. In that case
    # check each length, but avoid assuming the target takes a single value.
    positions = tag in ("text", "tspan") or (
        tag in ("animate", "set") and target in ("text", "tspan", None)
    )
    if (
        key == "d"
        and tag in ("path", "animate", "set", "glyph", "missing-glyph")
        or (key == "path" and tag in ("animateMotion", "textPath"))
    ):
        if not text and tag in ("animate", "set"):
            raise problem(attr, "动画路径不能为空", "E_SVG_PATH")
        return path_signature(text, attr)
    if key == "points" and tag in ("polygon", "polyline", "animate", "set"):
        count = len(numbers(text, attr, points=True))
        if count % 2:
            raise problem(attr, "points 需要成对的 x y 坐标")
        return count
    elif key == "viewBox":
        if min(numbers(text, attr, (4,))[2:]) < 0:
            raise problem(attr, "viewBox 宽高不能为负")
    elif key in TRANSFORM_FIELDS:
        if text != "none" and text not in CSS_KEYWORDS and not text.startswith("var("):
            transform(text, attr)
    elif key == "stroke-dasharray" or positions and key in TEXT_LENGTHS:
        if key == "stroke-dasharray" and text == "none":
            return
        if text in CSS_KEYWORDS or CSS_LENGTH_FUNCTION.search(text):
            return
        values = numbers(text, attr, lengths=True)
        if key == "stroke-dasharray" and (not values or min(values) < 0):
            raise problem(attr, "虚线长度必须是非空的非负长度列表")
    elif key == "rotate" and (tag in ("text", "tspan") or target in ("text", "tspan")):
        numbers(text, attr)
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
        if text in CSS_KEYWORDS or text == "auto" or CSS_LENGTH_FUNCTION.match(text):
            return
        if not (match := LENGTH.fullmatch(text)) or not math.isfinite(value := float(match[1])):
            raise problem(attr, f"{key} 需要有限数值或长度")
        if key in ("width", "height", "r", "rx", "ry", "stroke-width") and value < 0:
            raise problem(attr, f"{key} 不能为负")


def kernel_order(attr):
    if attr is None:
        return 3, 3
    values = numbers(attr.value, attr, (1, 2))
    if any(n <= 0 for n in values) or re.search("[.Ee]", attr.value):
        raise problem(attr, "卷积核的列数和行数必须是正整数")
    return int(values[0]), int(values[-1])


def color_size(attr):
    mode = attr.value.strip() if attr else "matrix"
    if mode == "matrix":
        return 20
    if mode in ("saturate", "hueRotate"):
        return 1
    if mode != "luminanceToAlpha":
        raise problem(attr, "未知的 feColorMatrix 类型")
    # SVG ignores values for luminanceToAlpha.
    return None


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


def animation(node, attrs, parent, strict):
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
    if strict and tag == "animate" and key in TRANSFORM_FIELDS:
        raise problem(
            attrs["attributeName"],
            f"普通 animate 无法可靠播放 {key} 动画，请改用 animateTransform",
            "E_SVG_ANIMATION",
        )
    if mode not in ("discrete", "linear", "paced", "spline"):
        raise problem(attrs["calcMode"], "无效的插值模式", "E_SVG_ANIMATION")
    kind = value("type", "translate")
    if tag == "animateTransform" and key not in TRANSFORM_FIELDS:
        raise problem(attrs["attributeName"], "animateTransform 需要变换属性", "E_SVG_ANIMATION")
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

    target = None
    matrix_size = None
    if (
        parent is not None
        and parent.namespace == SVG
        and not any(
            a.name.split(":")[-1] == "href" and a.namespace in ("", XLINK) for a in node.attributes
        )
    ):
        target = parent.local
        if target == "feColorMatrix" and key == "values":
            matrix_size = color_size(next((a for a in parent.attributes if a.name == "type"), None))
        if target == "feConvolveMatrix" and key == "kernelMatrix":
            order = next((a for a in parent.attributes if a.name == "order"), None)
            matrix_size = math.prod(kernel_order(order))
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
            elif matrix_size is not None:
                numbers(text, attr, (matrix_size,))
            else:
                signature = geometry(key, text, attr, tag, target)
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


def validate(vm, node, *, kernel_shape=None, parent=None):
    if node.namespace != SVG:
        return
    attrs = {a.name: a for a in node.attributes if not a.namespace}
    cost = sum(len(a.value) for a in attrs.values())
    vm.charge(node.offset, 1 + cost // 8, cost * 4)
    for key, attr in attrs.items():
        geometry(key, attr.value, attr, node.local)
    if node.local in ANIMATIONS or node.local == "set":
        animation(node, attrs, parent, vm.strict_svg)
    elif node.local == "feColorMatrix":
        size = color_size(attrs.get("type"))
        if size is not None and "values" in attrs:
            attr = attrs["values"]
            numbers(attr.value, attr, (size,))
    elif node.local == "feConvolveMatrix":
        width, height = kernel_order(attrs.get("order"))
        if "kernelMatrix" in attrs:
            attr = attrs["kernelMatrix"]
            if kernel_shape is not None and kernel_shape != (width, height):
                raise problem(attr, f"order 要求 {height} 行 {width} 列")
            numbers(attr.value, attr, (width * height,))


def validate_tree(vm, nodes):
    stack = [(node, None) for node in nodes]
    while stack:
        node, parent = stack.pop()
        if isinstance(node, Element):
            try:
                validate(vm, node, parent=parent)
            except VelaError as exc:
                exc.stack = vm.origins.get(id(node), ())
                exc.origin = node.name, node.offset
                raise
            stack.extend((child, node) for child in reversed(node.children))
