"""Validate and serialize captured SVG attribute arrays."""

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


def accepts_array(local, name):
    return (
        name in ("viewBox", "stroke-dasharray") or name in TRANSFORM_FIELDS
        or local in ("text", "tspan") and (name in TEXT_LENGTHS or name == "rotate")
        or local == "feColorMatrix" and name == "values"
        or local == "feConvolveMatrix" and name in ("order", "kernelMatrix")
    )


def array_value(vm, local, name, value, at):
    """Serialize a field that accepts a numeric array."""
    lengths = name == "stroke-dasharray" or name in TEXT_LENGTHS
    affine = name in TRANSFORM_FIELDS
    color = local == "feColorMatrix" and name == "values"

    attr = Attribute(name, "", at)
    if not value:
        raise problem(attr, "Expected a nonempty array")
    if affine and len(value) != 6:
        raise problem(attr, "An affine matrix requires 6 numbers")
    if name == "viewBox" and len(value) != 4:
        raise problem(attr, "Expected 4 numbers")

    nested = (color or name == "kernelMatrix") and isinstance(value[0], list)
    rows = value if nested else (value,)
    columns = len(rows[0])
    if color and nested and (len(rows), columns) != (4, 5):
        raise problem(attr, "A color matrix requires 4 rows and 5 columns")

    def atom(item):
        if isinstance(item, float):
            number, token = item, decimal(item)
        elif isinstance(item, str) and (
            match := (LENGTH if lengths else NUMBER).fullmatch(item.strip())
        ):
            number, token = float(match[1 if lengths else 0]), item
        else:
            raise problem(attr, "Expected a finite number or length" if lengths else "Expected a finite number")
        if not math.isfinite(number):
            raise problem(attr, "Expected a finite number")
        if name == "stroke-dasharray" and number < 0:
            raise problem(attr, "Dash lengths cannot be negative")
        return token

    def pieces():
        if affine:
            yield "matrix("
        for i, row in enumerate(rows):
            if not isinstance(row, list) or not columns or len(row) != columns:
                raise problem(attr, f"Matrix row {i + 1} is empty or has a different number of columns", row=i)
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
        raise VelaError(at, f"{name} cannot be an empty sequence", "E_SVG_VALUE")

    def atom(v):
        if isinstance(v, float) and math.isfinite(v):
            return decimal(v)
        if isinstance(v, str) and v.strip() and ";" not in v:
            return v
        raise VelaError(at, f"{name} requires finite numbers or nonempty strings without semicolons", "E_SVG_VALUE")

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
                raise VelaError(at, f"Invalid vector dimensions for {name}", "E_SVG_VALUE")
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
