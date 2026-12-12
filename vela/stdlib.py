"""Deterministic JavaScript built-ins. All callbacks re-enter the bounded interpreter."""

from __future__ import annotations

import math
import re
import struct
from dataclasses import dataclass
from functools import cmp_to_key

from .model import VelaError
from .values import (
    INF,
    MATH,
    NAN,
    UNDEFINED,
    UNSET,
    fixed,
    math_call,
    parse_float,
    parse_int,
    radix_string,
    truth,
    uint32,
    utf16,
)


@dataclass(frozen=True)
class Native:
    name: str


GLOBALS = {
    name: Native(name)
    for name in ("String", "Number", "Math", "Array", "Object", "Map", "Set", "parseFloat", "parseInt")
}
GLOBALS.update({"undefined": UNDEFINED, "Infinity": INF, "NaN": NAN})
ARRAY = {"push", "pop", "join", "slice", "map", "filter", "reduce", "forEach", "sort"}
STRING = {"padStart", "slice", "split", "replace"}
COLLECTION = {"has", "delete", "clear", "forEach", "keys", "values", "entries"}
MAP = COLLECTION | {"get", "set"}
SET = COLLECTION | {"add"}
STATIC = {"Object.keys", "Object.entries", "Object.values", "Array.from"}
METHODS = {
    name: Native(name)
    for name in MATH | ARRAY | STRING | MAP | SET | STATIC | {"isFinite", "toFixed", "toString", "next"}
}
INDEX = re.compile(r"(?:0|[1-9][0-9]*)")


def index_of(key):
    if len(key) < 11 and INDEX.fullmatch(key):
        return int(key)
    return None


def nullish(value):
    return value is None or value is UNDEFINED


def identity(value):
    # SameValueZero distinguishes booleans from numbers, coalesces NaNs and
    # zeroes, and compares objects by reference. Entries retain the original key.
    if isinstance(value, float) and math.isnan(value):
        return float, NAN
    if isinstance(value, (float, str, bool)):
        return type(value), value
    return type(value), id(value)


class Collection:
    def __init__(self, name):
        self.name = name
        self.index = {}
        self.entries = []


class Cursor:
    def __init__(self, iterator):
        self.iterator = iterator


class Library:
    def method(self, value, key):
        if isinstance(value, Native):
            if value is GLOBALS["Math"]:
                if key in ("PI", "E"):
                    return math.pi if key == "PI" else math.e
                if key in MATH:
                    return METHODS[key]
            if value is GLOBALS["Number"]:
                if key == "isFinite":
                    return METHODS[key]
                if key in ("parseInt", "parseFloat"):
                    return GLOBALS[key]
            if value in (GLOBALS["Array"], GLOBALS["Object"]):
                return METHODS.get(value.name + "." + key, UNSET)
        if isinstance(value, float) and key in ("toFixed", "toString"):
            return METHODS[key]
        if isinstance(value, list) and key in ARRAY or isinstance(value, str) and key in STRING:
            return METHODS[key]
        if isinstance(value, Collection):
            if key == "size":
                return float(len(value.index))
            if key in (MAP if value.name == "Map" else SET):
                return METHODS[key]
        if isinstance(value, Cursor) and key == "next":
            return METHODS[key]
        return UNSET

    def native(self, name, args, receiver, at):
        v = args[0] if args else UNDEFINED
        second = args[1] if len(args) > 1 else UNDEFINED
        if name == "Number":
            return self.numeric(v, at) if args else 0.0
        if name == "String":
            return self.string(self.text(v, at), at) if args else ""
        if name == "isFinite":
            return isinstance(v, float) and math.isfinite(v)
        if name in ("parseInt", "parseFloat"):
            text = self.text(v, at)
            self.charge(at, 1 + len(text) // 64)
            return (
                parse_float(text) if name == "parseFloat" else parse_int(text, self.numeric(second, at))
            )
        if name in MATH:
            return math_call(name, [self.numeric(x, at) for x in args])
        if isinstance(receiver, float) and name in ("toFixed", "toString"):
            if name == "toString":
                radix = 10 if v is UNDEFINED else self.numeric(v, at)
                if not 2 <= radix < 37:
                    raise VelaError(at, "toString 进制应为 2 至 36", "E_TYPE")
                return self.string(radix_string(receiver, int(radix)), at)
            n = self.numeric(v, at)
            n = 0 if math.isnan(n) else n
            if not -1 < n < 101:
                raise VelaError(at, "toFixed 位数应为 0 至 100", "E_TYPE")
            return self.string(fixed(receiver, int(n)), at)
        if name == "Array.from":
            return self.array_from(v, second, at)
        if name.startswith("Object."):
            out = []
            for key, value in self.own_items(v, at):
                self.capacity(len(out) + 1, at)
                if name == "Object.entries":
                    self.capacity(2, at, 2)
                    out.append([key, value])
                else:
                    out.append(key if name == "Object.keys" else value)
            return out
        if isinstance(receiver, str) and name in STRING:
            return self.string_method(name, receiver, v, second, at)
        if isinstance(receiver, list) and name in ARRAY:
            return self.array_method(name, receiver, args, v, at)
        if isinstance(receiver, Collection) and name in (MAP if receiver.name == "Map" else SET):
            return self.collection_method(name, receiver, v, second, at)
        if isinstance(receiver, Cursor) and name == "next":
            self.capacity(2, at, 2)
            item = next(receiver.iterator, UNSET)
            return {"value": UNDEFINED if item is UNSET else item, "done": item is UNSET}
        raise VelaError(at, f"调用 {name} 的对象类型错误", "E_TYPE")

    def iterable(self, value, at):
        if isinstance(value, (list, str)):
            return iter(value)
        if isinstance(value, Collection):
            return self.collection_items(value, "entries" if value.name == "Map" else "values", at)
        if isinstance(value, Cursor):
            return value.iterator
        raise VelaError(at, "需要数组、字符串、Map、Set 或迭代器", "E_TYPE")

    def own_items(self, value, at):
        if nullish(value):
            raise VelaError(at, "不能枚举空值", "E_TYPE")
        if isinstance(value, dict):
            self.charge(at, len(value), len(value) * 16)

            # Canonical array-index keys come first in numeric order.
            def order(key):
                index = index_of(key)
                return index if index is not None and index < 0xFFFFFFFF else 0xFFFFFFFF

            for key in sorted(value, key=order):
                yield key, value[key]
        elif isinstance(value, (list, str)):
            seq = self.units(value, at) if isinstance(value, str) else value
            for i, item in enumerate(seq):
                yield str(i), item

    def units(self, value, at):
        """Represent each UTF-16 code unit as one character until string() normalizes the result."""
        self.charge(at, 1 + len(value) // 64)
        if value.isascii() or not value:
            return value
        data = utf16(value)
        self.charge(at, 1, len(data) * 2)
        if len(data) == 2 * len(value):
            return value
        # Decode in bounded chunks, avoiding a list of millions of Python strings.
        return "".join(
            "".join(chr(x) for (x,) in struct.iter_unpack(">H", data[i : i + 8192]))
            for i in range(0, len(data), 8192)
        )

    def length(self, v, at):
        x = self.numeric(v, at)
        return 0 if math.isnan(x) or x <= 0 else int(min(x, 2**53 - 1))

    def bounds(self, n, start, stop, at):
        def bound(x, default):
            if x is UNDEFINED:
                return default
            f = self.numeric(x, at)
            i = 0 if math.isnan(f) else int(max(-n, min(n, f)))
            return i if i >= 0 else n + i

        return slice(bound(start, 0), bound(stop, n))

    def string_method(self, name, text, v, second, at):
        s = self.units(text, at)
        if name == "slice":
            return self.string(s[self.bounds(len(s), v, second, at)], at)
        if name == "padStart":
            count = self.length(v, at) - len(s)
            if count <= 0:
                return text
            pad = " " if second is UNDEFINED else self.units(self.text(second, at), at)
            if not pad:
                return text
            if count + len(s) > self.limits.string:
                raise VelaError(at, "补齐后字符串过长", "E_BUDGET")
            self.charge(at, size=4 * count)
            n, extra = divmod(count, len(pad))
            return self.string(pad * n + pad[:extra] + s, at)
        if name == "split":
            limit = 0xFFFFFFFF if second is UNDEFINED else uint32(self.numeric(second, at))
            if not limit:
                return []
            if v is UNDEFINED:
                self.capacity(1, at)
                return [text]
            sep = self.units(self.text(v, at), at)
            if not sep:
                n = min(limit, len(s))
                self.capacity(n, at, n)
                return list(s[:n])
            # Reserve before splitting even for a very long, delimiter-only input.
            n = min(limit, s.count(sep) + 1)
            self.capacity(n, at, n)
            return [self.string(item, at) for item in s.split(sep, n)[:n]]
        needle = self.units(self.text(v, at), at)
        start = s.find(needle)
        if start < 0:
            return text
        before, after = s[:start], s[start + len(needle) :]
        if self.is_callable(second):
            replacement = self.text(
                self.call(second, [self.string(needle, at), float(start), text], at), at
            )
            return self.join([before, replacement, after], "", at)
        template = self.text(second, at)
        tokens = {"$": "$", "&": needle, "`": before, "'": after}
        parts = [before]
        cursor = 0
        length = len(before) + len(after)
        for match in re.finditer(r"\$([$&`'])", template):
            piece = template[cursor : match.start()]
            inserted = tokens[match[1]]
            length += len(piece) + len(inserted)
            if length > self.limits.string:
                raise VelaError(at, "替换结果过长", "E_BUDGET")
            self.charge(at, size=32)
            parts.extend((piece, inserted))
            cursor = match.end()
        parts.extend((template[cursor:], after))
        return self.join(parts, "", at)

    def array_from(self, source, mapper, at):
        if mapper is not UNDEFINED:
            self.require_callback(mapper, at)
        if isinstance(source, (list, str, Collection, Cursor)):
            values = self.iterable(source, at)
        elif nullish(source):
            raise VelaError(at, "Array.from 不能读取空值", "E_TYPE")
        else:
            size = self.length(source.get("length", UNDEFINED), at) if isinstance(source, dict) else 0
            self.capacity(size, at, 0)
            values = (source.get(str(i), UNDEFINED) for i in range(size))
        out = []
        for i, item in enumerate(values):
            self.capacity(i + 1, at)
            out.append(item if mapper is UNDEFINED else self.call(mapper, [item, float(i)], at))
        return out

    def array_method(self, name, receiver, args, v, at):
        n = len(receiver)
        if name == "push":
            self.capacity(n + len(args), at, len(args))
            receiver.extend(args)
            return float(len(receiver))
        if name == "pop":
            return receiver.pop() if n else UNDEFINED
        if name == "join":
            return self.join(receiver, "," if v is UNDEFINED else self.text(v, at), at)
        if name == "slice":
            part = self.bounds(n, v, args[1] if len(args) > 1 else UNDEFINED, at)
            size = max(0, part.stop - part.start)
            self.capacity(size, at, size)
            return receiver[part]
        if name == "sort":
            return self.sort_array(receiver, v, at)
        self.require_callback(v, at)
        if name == "map":
            self.capacity(n, at, n)
        result = []
        acc = args[1] if len(args) > 1 else UNSET
        for i in range(n):
            if i >= len(receiver):
                if name == "map":
                    raise VelaError(at, "map 结果不能产生空位", "E_UNSUPPORTED")
                break
            item = receiver[i]
            params = [item, float(i), receiver]
            if name == "reduce":
                acc = item if acc is UNSET else self.call(v, [acc, *params], at)
            else:
                value = self.call(v, params, at)
                if name == "map":
                    result.append(value)
                elif name == "filter" and truth(value):
                    self.capacity(len(result) + 1, at)
                    result.append(item)
        if name == "reduce":
            if acc is UNSET:
                raise VelaError(at, "空数组 reduce 需要初始值", "E_TYPE")
            return acc
        return UNDEFINED if name == "forEach" else result

    def sort_array(self, receiver, callback, at):
        if callback is not UNDEFINED:
            self.require_callback(callback, at)
        n = len(receiver)
        self.charge(at, n, 64 * n)
        items = [x for x in receiver if x is not UNDEFINED]

        def compare(a, b):
            if callback is UNDEFINED:
                x, y = self.text(a, at), self.text(b, at)
                self.charge(at, 1 + (len(x) + len(y)) // 64)
                x, y = utf16(x), utf16(y)
                return (x > y) - (x < y)
            result = self.numeric(self.call(callback, [a, b], at), at)
            return 0 if math.isnan(result) else result

        items.sort(key=cmp_to_key(compare))
        items.extend([UNDEFINED] * (n - len(items)))
        receiver[:n] = items
        return receiver

    def construct(self, name, args, at):
        self.charge(at, size=128)
        result = Collection(name)
        if not args or nullish(args[0]):
            return result
        for entry in self.iterable(args[0], at):
            if name == "Set":
                self.collection_method("add", result, entry, entry, at)
            else:
                if not isinstance(entry, (list, dict)):
                    raise VelaError(at, "Map 输入项需要键值对", "E_TYPE")
                key = self.get((entry, "0"), at)
                value = self.get((entry, "1"), at)
                self.collection_method("set", result, key, value, at)
        return result

    def live_entries(self, obj, at):
        # A deletion leaves a hole so that active iterators see reinsertion
        # at the end. Count skipped slots too, including after clear().
        for entry in obj.entries:
            self.charge(at)
            if entry is not None:
                yield entry

    def collection_items(self, obj, mode, at):
        for key, value in self.live_entries(obj, at):
            if mode == "entries":
                self.capacity(2, at, 2)
                yield [key, value]
            else:
                yield key if mode == "keys" else value

    def collection_method(self, name, obj, key, value, at):
        self.charge(at)
        if name == "clear":
            self.charge(at, len(obj.index))
            for pos in obj.index.values():
                obj.entries[pos] = None
            obj.index.clear()
            return UNDEFINED
        if name == "forEach":
            self.require_callback(key, at)
            for k, v in self.live_entries(obj, at):
                self.call(key, [v, k, obj], at)
            return UNDEFINED
        if name in ("keys", "values", "entries"):
            self.charge(at, size=128)
            return Cursor(self.collection_items(obj, name, at))
        if isinstance(key, float) and key == 0:
            key = 0.0
        if isinstance(key, str):
            self.charge(at, 1 + len(key) // 64)
        token = identity(key)
        pos = obj.index.get(token)
        if name == "has":
            return pos is not None
        if name == "get":
            return UNDEFINED if pos is None else obj.entries[pos][1]
        if name == "delete":
            if pos is not None:
                obj.entries[pos] = None
                del obj.index[token]
            return pos is not None
        if pos is None:
            self.capacity(len(obj.index) + 1, at)
            self.charge(at, size=128)
            pos = obj.index[token] = len(obj.entries)
            obj.entries.append(None)
        obj.entries[pos] = (key, key if obj.name == "Set" else value)
        return obj
