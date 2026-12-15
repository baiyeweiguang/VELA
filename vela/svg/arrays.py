"""Freeze supported SVG attribute arrays while their source field is evaluated."""

from __future__ import annotations

import math

from ..common.errors import VelaError
from ..vm.values import decimal
from .checks import (
    LENGTH,
    NUMBER,
    TEXT_LENGTHS,
    TRANSFORM_FIELDS,
    key_error,
    problem,
)
from .model import Attribute


def array_value(vm, local, name, value, at):
    """Return SVG text, or None for fields without an array representation."""
    text = local in ("text", "tspan")
    lengths = name == "stroke-dasharray" or text and name in TEXT_LENGTHS
    affine = name in TRANSFORM_FIELDS
    color = local == "feColorMatrix" and name == "values"
    convolve = local == "feConvolveMatrix" and name in ("order", "kernelMatrix")
    if not (
        lengths or affine or color or convolve or name == "viewBox" or text and name == "rotate"
    ):
        return None

    attr = Attribute(name, "", at)
    if not value:
        raise problem(attr, "不能是空数组")
    if affine and len(value) != 6:
        raise problem(attr, "仿射矩阵需要 6 个数")
    if name == "viewBox" and len(value) != 4:
        raise problem(attr, "需要 4 个数")

    nested = (color or name == "kernelMatrix") and isinstance(value[0], list)
    rows = value if nested else (value,)
    columns = len(rows[0])
    if color and nested and (len(rows), columns) != (4, 5):
        raise problem(attr, "颜色矩阵需要 4 行 5 列")

    def atom(item):
        if isinstance(item, float):
            number, token = item, decimal(item)
        elif isinstance(item, str) and (
            match := (LENGTH if lengths else NUMBER).fullmatch(item.strip())
        ):
            number, token = float(match[1 if lengths else 0]), item
        else:
            raise problem(attr, "需要有限数值或长度" if lengths else "需要有限数值")
        if not math.isfinite(number):
            raise problem(attr, "需要有限数值")
        if name == "stroke-dasharray" and number < 0:
            raise problem(attr, "虚线长度不能为负")
        return token

    def pieces():
        if affine:
            yield "matrix("
        for i, row in enumerate(rows):
            if not isinstance(row, list) or not columns or len(row) != columns:
                raise problem(attr, f"矩阵第 {i + 1} 行为空或列数不一致", row=i)
            for j, item in enumerate(row):
                try:
                    if i or j:
                        yield " "
                    yield atom(item)
                except VelaError as exc:
                    exc.details.update(index=i * columns + j)
                    if nested:
                        exc.details.update(row=i, column=j)
                    raise
        if affine:
            yield ")"

    try:
        return vm.build_string(pieces(), at)
    except VelaError as exc:
        exc.details.update(attribute=name)
        raise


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
