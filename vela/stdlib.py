"""Compile-time JavaScript built-ins and bounded callback execution."""

from __future__ import annotations

import math
import re
import struct
from dataclasses import dataclass
from functools import cmp_to_key

from . import geometry_api, json_api
from .matrix import Matrix
from .model import VelaError
from .path_metrics import Path2D
from .values import (
    INF,
    MATH,
    MATH_CONSTANTS,
    NAN,
    UNDEFINED,
    UNSET,
    WHITESPACE,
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
    for name in (
        "String",
        "Number",
        "Math",
        "Array",
        "Object",
        "Map",
        "Set",
        "JSON",
        "parseFloat",
        "parseInt",
        "matrix",
        "Path2D",
        "camera",
        *geometry_api.QUERIES,
    )
}
GLOBALS.update({"undefined": UNDEFINED, "Infinity": INF, "NaN": NAN})
ITERATORS = {"keys", "values", "entries"}
ARRAY = ITERATORS | {
    "push",
    "pop",
    "shift",
    "unshift",
    "fill",
    "splice",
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
    "toReversed",
    "toSorted",
    "find",
    "findIndex",
    "some",
    "every",
    "includes",
    "at",
}
STRING = {
    "padStart",
    "padEnd",
    "slice",
    "split",
    "replace",
    "replaceAll",
    "trim",
    "repeat",
    "startsWith",
    "endsWith",
    "includes",
}
COLLECTION = ITERATORS | {"has", "delete", "clear", "forEach"}
MAP = COLLECTION | {"get", "set"}
SET = COLLECTION | {"add"}
STATIC = {
    "camera.project",
    "JSON.parse",
    "JSON.stringify",
    "Object.keys",
    "Object.entries",
    "Object.values",
    "Object.fromEntries",
    "Object.groupBy",
    "Map.groupBy",
    "Array.from",
    "Array.isArray",
}
CURVE_METHODS = {"getLength", "getPointAt", "getTangentAt", "getFrameAt", "getSpacedPoints"}
METHODS = {
    name: Native(name)
    for name in MATH
    | ARRAY
    | STRING
    | MAP
    | SET
    | STATIC
    | geometry_api.MATRIX_METHODS
    | geometry_api.PATH_METHODS
    | CURVE_METHODS
    | {"random", "isFinite", "isInteger", "toFixed", "toString", "next"}
}
INDEX = re.compile(r"(?:0|[1-9][0-9]*)")


def index_of(key):
    if len(key) < 11 and INDEX.fullmatch(key):
        return int(key)
    return None


def nullish(value):
    return value is None or value is UNDEFINED


def is_curve(vm, value):
    module = getattr(getattr(vm, "backend3d", None), "stdlib", None)
    return module is not None and isinstance(value, module.Curve)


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
    def bind_callback(self, fn, at, count=None, *, array=False):
        """Bind once per batch with no intervening calls to other user functions."""
        if self.numeric_call:
            # Short maps are cheaper directly on the native VM. Keep the
            # existing threshold for the Python VM and animation sampling.
            minimum = 16 if array and self.vm["used"] == "cpp" else 4
            if count is None or count >= minimum:
                from .numeric import bind_numeric

                return bind_numeric(self, fn, at)
        return lambda args: self.call(fn, args, at)

    def method(self, value, key):
        if isinstance(value, Native):
            if value is GLOBALS["Math"]:
                if key in MATH_CONSTANTS:
                    return MATH_CONSTANTS[key]
                if key in MATH or key == "random":
                    return METHODS[key]
            if value is GLOBALS["Number"]:
                if key in ("isFinite", "isInteger"):
                    return METHODS[key]
                if key in ("parseInt", "parseFloat"):
                    return GLOBALS[key]
            if value.name in ("Array", "Object", "Map", "JSON", "camera"):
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
        if isinstance(value, Matrix) and key in geometry_api.MATRIX_METHODS:
            return METHODS[key]
        if key in CURVE_METHODS and is_curve(self, value):
            return METHODS[key]
        if isinstance(value, Path2D) and key in geometry_api.PATH_METHODS:
            return METHODS[key]
        return UNSET

    def native(self, name, args, receiver, at):
        if self.initializing_module and name in ("random", "camera.project", "getLocalMatrix", "getCTM"):
            raise VelaError(at, f"模块初始化期间不能调用 {name}", "E_MODULE")
        v = args[0] if args else UNDEFINED
        second = args[1] if len(args) > 1 else UNDEFINED
        if name == "matrix":
            return geometry_api.matrix_value(self, args, at)
        if name in geometry_api.QUERIES:
            return geometry_api.current_matrix(self, name == "getLocalMatrix", args, at)
        if isinstance(receiver, Matrix) and name in geometry_api.MATRIX_METHODS:
            return geometry_api.matrix_method(self, receiver, name, args, at)
        if name in CURVE_METHODS:
            if not is_curve(self, receiver):
                raise VelaError(at, f"{name} 需要三维曲线接收者", "E_TYPE")
            return receiver._evaluate(self, at, name, args)
        if isinstance(receiver, Path2D):
            if name == "getTotalLength":
                if args:
                    raise VelaError(at, "getTotalLength 不接受参数", "E_TYPE")
                return receiver.getTotalLength()
            if name == "getPointAtLength":
                if len(args) != 1:
                    raise VelaError(at, "getPointAtLength 需要一个距离", "E_TYPE")
                self.charge(at, 32, 256)
                self.capacity(2, at, 2)
                return receiver.getPointAtLength(v, at)
        if name == "camera.project" or name.startswith("std:3d."):
            return self.backend3d.model(self, name, args, at)
        if name == "Number":
            return self.numeric(v, at) if args else 0.0
        if name == "String":
            return self.string(self.text(v, at), at) if args else ""
        if name == "isFinite":
            return isinstance(v, float) and math.isfinite(v)
        if name == "isInteger":
            return isinstance(v, float) and v.is_integer()
        if name == "random":
            return self.random_number()
        if name.startswith("std:audio."):
            from .stdaudio import construct

            return construct(self, name.removeprefix("std:audio."), args, at)
        if name.startswith("audio["):
            from .audio_plan import read

            return read(self, self.waveforms[name], args, at)
        if name == "mdct":
            from .mdct import Waveform, prepare

            if len(args) != 1:
                raise VelaError(at, "mdct 需要一份频谱数据", "E_TYPE")
            # Both VMs dispatch by name. The wave owns its spectra
            # and cached PCM. Neither side keeps the other alive.
            wave = Waveform(f"mdct[{next(self.waveform_ids)}]", prepare(self, v, at))
            self.waveforms[wave.name] = wave
            return wave
        if name.startswith("mdct["):
            return self.waveforms[name].sample(self, v, at)
        if name == "noise":
            from .audio import noise

            if not 1 <= len(args) <= 2:
                raise VelaError(at, "noise 需要采样序号和可选种子", "E_TYPE")
            try:
                return noise(*args)
            except ValueError as exc:
                raise VelaError(at, str(exc), "E_TYPE") from exc
        if name == "JSON.parse":
            return json_api.parse(self, v, second, at)
        if name == "JSON.stringify":
            return json_api.stringify(self, v, second, args[2] if len(args) > 2 else UNDEFINED, at)
        if name in ("parseInt", "parseFloat"):
            text = self.text(v, at)
            self.charge(at, 1 + len(text) // 64)
            return (
                parse_float(text)
                if name == "parseFloat"
                else parse_int(text, self.numeric(second, at))
            )
        if name in MATH:
            if name in ("sin", "cos") and self.native_sincos and args:
                angle = self.numeric(v, at)
                if angle:  # Keep +0 and -0 distinct outside the cache.
                    return self.native_sincos(angle)[name == "cos"]
                return angle if name == "sin" else 1.0
            if name not in ("hypot", "min", "max"):
                args = args[:2] if name in ("atan2", "pow", "imul") else args[:1]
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
        if name in ("Object.groupBy", "Map.groupBy"):
            return self.group_by(v, second, name == "Map.groupBy", at)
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

    def group_by(self, source, callback, as_map, at):
        self.require_callback(callback, at)
        self.charge(at, size=128)
        result = Collection("Map") if as_map else {}
        for i, item in enumerate(self.iterable(source, at)):
            key = self.call(callback, [item, float(i)], at)
            if as_map:
                group = self.collection_method("get", result, key, UNDEFINED, at)
                if group is UNDEFINED:
                    group = []
                    self.collection_method("set", result, key, group, at)
            else:
                key = self.property_key(key, at)
                if key not in result:
                    self.capacity(len(result) + 1, at)
                    result[key] = []
                group = result[key]
            self.capacity(len(group) + 1, at)
            group.append(item)
        return result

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
        if name == "trim":
            return self.string(s.strip(WHITESPACE), at)
        if name == "repeat":
            times = self.numeric(v, at)
            if math.isinf(times) or times <= -1:
                raise VelaError(at, "repeat 次数必须是非负有限整数", "E_TYPE")
            count = 0 if math.isnan(times) else int(times)
            if not s or not count:
                return ""
            size = len(s) * count
            if size > self.limits.string:
                raise self.exceeded(at, "string", size)
            self.charge(at, size=4 * size)
            return self.string(s * count, at)
        if name in ("startsWith", "endsWith", "includes"):
            needle = self.units(self.text(v, at), at)
            if name == "endsWith" and second is UNDEFINED:
                pos = len(s)
            else:
                pos = min(len(s), self.length(second, at))
            if name == "startsWith":
                return s.startswith(needle, pos)
            if name == "endsWith":
                return s.endswith(needle, 0, pos)
            return s.find(needle, pos) >= 0
        if name == "slice":
            return self.string(s[self.bounds(len(s), v, second, at)], at)
        if name in ("padStart", "padEnd"):
            count = self.length(v, at) - len(s)
            if count <= 0:
                return text
            pad = " " if second is UNDEFINED else self.units(self.text(second, at), at)
            if not pad:
                return text
            if count + len(s) > self.limits.string:
                raise self.exceeded(at, "string", count + len(s))
            self.charge(at, size=4 * count)
            n, extra = divmod(count, len(pad))
            padding = pad * n + pad[:extra]
            return self.string(padding + s if name == "padStart" else s + padding, at)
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
        return self.replace(text, s, needle, second, name == "replaceAll", at)

    def replace(self, text, s, needle, replacement, replace_all, at):
        # Search and callbacks use UTF-16 offsets. Empty needles match at
        # every code-unit boundary, including the end of the string.
        callback = self.is_callable(replacement)
        template = None if callback else self.units(self.text(replacement, at), at)
        first = s.find(needle)
        if first < 0:
            return text

        def pieces():
            start, cursor = first, 0
            while start >= 0:
                self.charge(at)
                end = start + len(needle)
                yield s[cursor:start]
                if callback:
                    value = self.call(
                        replacement, [self.string(needle, at), float(start), text], at
                    )
                    yield self.text(value, at)
                else:
                    self.charge(at, 1 + len(template) // 64)
                    pos = 0
                    for match in re.finditer(r"\$([$&`'])", template):
                        yield template[pos : match.start()]
                        token = match[1]
                        if token == "`":
                            yield s[:start]
                        elif token == "'":
                            yield s[end:]
                        else:
                            yield needle if token == "&" else "$"
                        pos = match.end()
                    yield template[pos:]
                cursor = end
                if not replace_all:
                    break
                start = s.find(needle, end if needle else end + 1)
            yield s[cursor:]

        return self.build_string(pieces(), at)

    def array_from(self, source, mapper, at):
        if mapper is not UNDEFINED:
            self.require_callback(mapper, at)
        if isinstance(source, (list, str, Collection, Cursor)):
            values = self.iterable(source, at)
            size = len(source) if isinstance(source, (list, str)) else None
        elif nullish(source):
            raise VelaError(at, "Array.from 不能读取空值", "E_TYPE")
        else:
            size = (
                self.length(source.get("length", UNDEFINED), at) if isinstance(source, dict) else 0
            )
            self.capacity(size, at, 0)
            values = (source.get(str(i), UNDEFINED) for i in range(size))
        call = self.bind_callback(mapper, at, size, array=True) if mapper is not UNDEFINED else None
        out = []
        for i, item in enumerate(values):
            self.capacity(i + 1, at)
            out.append(item if call is None else call([item, float(i)]))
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
        if name in ("toReversed", "toSorted"):
            self.capacity(n, at, n)
            if name == "toReversed":
                return receiver[::-1]
            return self.sort_array(receiver.copy(), v, at)
        if name == "reverse":
            self.charge(at, n)
            receiver.reverse()
            return receiver
        if name in ("push", "unshift"):
            self.capacity(n + len(args), at, len(args))
            if name == "unshift" and args:
                self.charge(at, n)
                receiver[:0] = args
            else:
                receiver.extend(args)
            return float(len(receiver))
        if name in ("pop", "shift"):
            if name == "shift":
                self.charge(at, n)
            return receiver.pop(0 if name == "shift" else -1) if n else UNDEFINED
        if name == "fill":
            start = args[1] if len(args) > 1 else UNDEFINED
            end = args[2] if len(args) > 2 else UNDEFINED
            part = self.bounds(n, start, end, at)
            self.charge(at, max(0, part.stop - part.start))
            for i in range(part.start, part.stop):
                receiver[i] = v
            return receiver
        if name == "splice":
            start = self.bounds(n, v, UNDEFINED, at).start
            count = n - start if len(args) == 1 else 0
            if len(args) >= 2:
                count = min(n - start, self.length(args[1], at))
            added = max(0, len(args) - 2)
            self.capacity(n - count + added, at, added)
            self.capacity(count, at, count)
            if added != count:
                self.charge(at, n - start - count)
            removed = receiver[start : start + count]
            receiver[start : start + count] = args[2:]
            return removed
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
        count = n - 1 if name == "reduce" and acc is UNSET else n
        call = self.bind_callback(callback, at, count, array=True)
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
                acc = item if acc is UNSET else call([acc, *params])
                continue
            value = call(params)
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
        if name == "Path2D":
            if len(args) > 1:
                raise VelaError(at, "Path2D 最多接受一个参数", "E_TYPE")
            return Path2D(self, args[0] if args and args[0] is not UNDEFINED else "", at)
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
