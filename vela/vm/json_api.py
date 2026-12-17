"""JSON for VELA data. Containers, callbacks and output share the runtime budget."""

import json
import math
import re

from ..common.errors import VelaError
from .binary import Bytes, TypedArray
from .values import UNDEFINED, decimal


def invalid_constant(name):
    # The Python decoder otherwise accepts Infinity and NaN as JSON literals.
    raise ValueError(name)


SCALAR = json.JSONDecoder(parse_float=float, parse_int=float, parse_constant=invalid_constant)
SPACE = re.compile(r"[ \r\n\t]*")
SURROGATES = re.compile(r"[\ud800-\udfff]")


def parse(vm, source, reviver, at):
    text = vm.text(source, at)
    vm.charge(at, 1 + len(text) // 64)
    pos = 0

    def take(token):
        nonlocal pos
        pos = SPACE.match(text, pos).end()
        if text.startswith(token, pos):
            pos += 1
            return True
        return False

    def invalid():
        return VelaError(at, f"Invalid JSON at character offset {pos}", "E_TYPE")

    def scalar():
        nonlocal pos
        try:
            value, pos = SCALAR.raw_decode(text, pos)
        except ValueError:
            raise invalid() from None
        return vm.string(value, at) if isinstance(value, str) else value

    def read(depth):
        nonlocal pos
        vm.charge(at)
        # Decode only one scalar at a time. Check limits before growing an
        # array or descending into an object, even on malformed input.
        pos = SPACE.match(text, pos).end()
        if pos == len(text):
            raise invalid()
        if text[pos] not in "[{":
            return scalar()
        if depth >= vm.limits.depth:
            raise vm.exceeded(at, "depth", depth + 1)
        obj = text[pos] == "{"
        pos += 1
        close = "}" if obj else "]"
        vm.charge(at, size=96)
        result = {} if obj else []
        if take(close):
            return result
        while True:
            if obj:
                pos = SPACE.match(text, pos).end()
                if not text.startswith('"', pos):
                    raise invalid()
                key = vm.property_key(scalar(), at)
                if not take(":"):
                    raise invalid()
                vm.capacity(len(result) + int(key not in result), at)
                result[key] = read(depth + 1)
            else:
                vm.capacity(len(result) + 1, at)
                result.append(read(depth + 1))
            if take(close):
                return result
            if not take(","):
                raise invalid()

    def revive(key, value):
        if isinstance(value, list):
            for i, item in enumerate(value):
                updated = revive(str(i), item)
                if updated is UNDEFINED:
                    raise VelaError(at, "A JSON.parse callback cannot create array holes", "E_UNSUPPORTED")
                value[i] = updated
        elif isinstance(value, dict):
            for k, item in vm.own_items(value, at):
                updated = revive(k, item)
                if updated is UNDEFINED:
                    del value[k]
                else:
                    value[k] = updated
        return vm.call(reviver, [key, value], at)

    result = read(0)
    pos = SPACE.match(text, pos).end()
    if pos != len(text):
        raise invalid()
    return revive("", result) if vm.is_callable(reviver) else result


def quote(text):
    # Keep non-ASCII characters verbatim but escape isolated UTF-16 surrogates.
    # Chunk escaping so repeated control characters cannot expand unboundedly
    # before the runtime has a chance to check the string budget.
    yield '"'
    for start in range(0, len(text), 4096):
        escaped = json.dumps(text[start : start + 4096], ensure_ascii=False)[1:-1]
        yield SURROGATES.sub(lambda m: f"\\u{ord(m[0]):04x}", escaped)
    yield '"'


def stringify(vm, value, replacer, space, at):
    gap = ""
    if isinstance(space, float):
        gap = " " * min(10, vm.length(space, at))
    elif isinstance(space, str):
        gap = vm.units(space, at)[:10]

    callback = vm.is_callable(replacer)
    keys = None
    if isinstance(replacer, list):
        keys = {}
        vm.charge(at, len(replacer), 64 * len(replacer))
        for item in replacer:
            if isinstance(item, (str, float)):
                keys[vm.property_key(item, at)] = None

    def transform(key, item):
        vm.charge(at)
        if isinstance(item, dict) and vm.is_callable(item.get("toJSON")):
            item = vm.call(item["toJSON"], [key], at)
        if callback:
            item = vm.call(replacer, [key, item], at)
        return UNDEFINED if vm.type_of(item) == "function" else item

    def members(obj):
        if isinstance(obj, list):
            # Length and property lists are snapshotted, values are read live.
            for i in range(len(obj)):
                yield str(i), obj[i] if i < len(obj) else UNDEFINED
        elif isinstance(obj, dict):
            names = keys if keys is not None else [k for k, _ in vm.own_items(obj, at)]
            for key in names:
                yield key, obj.get(key, UNDEFINED)

    active = set()

    def encode(item, depth):
        if isinstance(item, str):
            yield from quote(item)
        elif isinstance(item, float):
            yield decimal(item) if math.isfinite(item) else "null"
        elif isinstance(item, bool):
            yield "true" if item else "false"
        elif item is None or item is UNDEFINED:
            yield "null"
        elif isinstance(item, (Bytes, TypedArray)):
            raise VelaError(at, "JSON.stringify cannot encode binary data", "E_TYPE")
        else:
            if id(item) in active:
                raise VelaError(at, "JSON.stringify encountered a circular reference", "E_TYPE")
            if depth >= vm.limits.depth:
                raise vm.exceeded(at, "depth", depth + 1)
            active.add(id(item))
            array = isinstance(item, list)
            yield "[" if array else "{"
            first = True
            for key, member in members(item):
                child = transform(key, member)
                if not array and child is UNDEFINED:
                    continue
                if not first:
                    yield ","
                first = False
                if gap:
                    yield "\n" + gap * (depth + 1)
                if not array:
                    yield from quote(key)
                    yield ": " if gap else ":"
                yield from encode(child, depth + 1)
            if gap and not first:
                yield "\n" + gap * depth
            yield "]" if array else "}"
            active.remove(id(item))

    root = transform("", value)
    return UNDEFINED if root is UNDEFINED else vm.build_string(encode(root, 0), at)
