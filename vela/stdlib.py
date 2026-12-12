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
ITERATORS = {"keys", "values", "entries"}
ARRAY = ITERATORS | {
    "push",
    "pop",
    "join",
    "slice",
    "map",
    "filter",
    "reduce",
    "forEach",
    "sort",
    "flat",
    "flatMap",
    "concat",
    "reverse",
    "find",
    "findIndex",
    "some",
    "every",
    "includes",
    "at",
}
STRING = {"padStart", "slice", "split", "replace"}
COLLECTION = ITERATORS | {"has", "delete", "clear", "forEach"}
MAP = COLLECTION | {"get", "set"}
SET = COLLECTION | {"add"}
STATIC = {
    "Object.keys",
    "Object.entries",
    "Object.values",
    "Object.fromEntries",
    "Array.from",
    "Array.isArray",
}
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
        if name == "Array.isArray":
            return isinstance(v, list)
        if name == "Object.fromEntries":
            result = {}
            self.charge(at, size=80)
            for entry in self.iterable(v, at):
                key, value = self.entry_pair(entry, at)
                key = self.property_key(key, at)
                self.capacity(len(result) + int(key not in result), at)
                result[key] = value
            return result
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

    def array_items(self, receiver, mode, at):
        # A live iterator sees appends until its first exhaustion.
        for i, item in enumerate(receiver):
            self.charge(at)
            if mode == "entries":
                self.capacity(2, at, 2)
                yield [float(i), item]
            else:
                yield float(i) if mode == "keys" else item

    def append_one_level(self, out, item, at):
        # Only arrays spread here. Strings, collections and cursors stay intact.
        if isinstance(item, list):
            self.extend_sequence(out, item, at)
        else:
            self.capacity(len(out) + 1, at)
            out.append(item)

    def flatten(self, receiver, depth, at):
        # Compare the positive integer level directly with the numeric depth.
        # This rounds fractions down and skips descent for NaN or negative depths.
        depth = 1 if depth is UNDEFINED else self.numeric(depth, at)
        out = []
        stack = [(id(receiver), iter(receiver))]
        # A cycle with finite depth is valid. Only detect cycles early when the
        # requested depth cannot fit in the remaining step or allocation budget.
        frame_bytes = 160
        max_levels = min(
            self.limits.steps - self.steps,
            (self.limits.allocation - self.allocated) // frame_bytes,
        )
        active = {id(receiver)} if depth >= max_levels + 1 else None
        while stack:
            key, items = stack[-1]
            item = next(items, UNSET)
            if item is UNSET:
                stack.pop()
                if active is not None:
                    active.remove(key)
            elif isinstance(item, list) and len(stack) <= depth:
                self.charge(at, size=frame_bytes)
                if active is not None:
                    if id(item) in active:
                        raise VelaError(at, "循环数组展开超出执行预算", "E_BUDGET")
                    active.add(id(item))
                stack.append((id(item), iter(item)))
            else:
                self.capacity(len(out) + 1, at)
                out.append(item)
        return out

    def array_method(self, name, receiver, args, v, at):
        n = len(receiver)
        if name in ITERATORS:
            self.charge(at, size=128)
            return Cursor(self.array_items(receiver, name, at))
        if name == "at":
            index = self.numeric(v, at)
            if math.isinf(index):
                return UNDEFINED
            index = 0 if math.isnan(index) else int(index)
            return receiver[index] if -n <= index < n else UNDEFINED
        if name == "includes":
            if not n:
                return False
            start = self.bounds(n, args[1] if len(args) > 1 else UNDEFINED, UNDEFINED, at).start
            token = identity(v)
            for i in range(start, n):
                item = receiver[i]
                self.charge(at, 1 + (len(item) // 64 if isinstance(item, str) else 0))
                if identity(item) == token:
                    return True
            return False
        if name == "concat":
            out = []
            self.extend_sequence(out, receiver, at)
            for item in args:
                self.append_one_level(out, item, at)
            return out
        if name == "flat":
            return self.flatten(receiver, v, at)
        if name == "reverse":
            self.charge(at, n)
            receiver.reverse()
            return receiver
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
        return self.array_callback(name, receiver, v, args[1] if len(args) > 1 else UNSET, at)

    def array_callback(self, name, receiver, callback, acc, at):
        n = len(receiver)
        self.require_callback(callback, at)
        if name == "map":
            self.capacity(n, at, n)
        result = []
        for i in range(n):
            if i < len(receiver):
                item = receiver[i]
            elif name in ("find", "findIndex"):
                item = UNDEFINED
            else:
                if name == "map":
                    raise VelaError(at, "map 结果不能产生空位", "E_UNSUPPORTED")
                break
            params = [item, float(i), receiver]
            if name == "reduce":
                acc = item if acc is UNSET else self.call(callback, [acc, *params], at)
                continue
            value = self.call(callback, params, at)
            if name == "map":
                result.append(value)
            elif name == "flatMap":
                self.append_one_level(result, value, at)
            elif name == "filter" and truth(value):
                self.capacity(len(result) + 1, at)
                result.append(item)
            elif name == "every" and not truth(value):
                return False
            elif name == "some" and truth(value):
                return True
            elif name in ("find", "findIndex") and truth(value):
                return item if name == "find" else float(i)
        if name == "reduce":
            if acc is UNSET:
                raise VelaError(at, "空数组 reduce 需要初始值", "E_TYPE")
            return acc
        if name in ("some", "every"):
            return name == "every"
        if name == "findIndex":
            return -1.0
        return UNDEFINED if name in ("forEach", "find") else result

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

    def entry_pair(self, entry, at):
        if not isinstance(entry, (list, dict)):
            raise VelaError(at, "输入项需要键值对", "E_TYPE")
        return self.get((entry, "0"), at), self.get((entry, "1"), at)

    def construct(self, name, args, at):
        self.charge(at, size=128)
        result = Collection(name)
        if not args or nullish(args[0]):
            return result
        for entry in self.iterable(args[0], at):
            if name == "Set":
                self.collection_method("add", result, entry, entry, at)
            else:
                key, value = self.entry_pair(entry, at)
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
        if name in ITERATORS:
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
