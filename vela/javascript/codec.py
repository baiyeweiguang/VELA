"""The by-value wire format shared with worker.mjs."""

import json
import math

from ..common.errors import VelaError
from ..vm.binary import WIDTHS, Bytes, TypedArray, from_buffer
from ..vm.values import negative


MAX_METADATA = 16 * 1024**2
MAX_BINARY = 128 * 1024**2
MAX_DEPTH = 128
MAX_VALUES = 1_000_000


def check_sizes(vm, at, metadata, binary):
    if binary > vm.limits.export_bytes:
        raise vm.exceeded(at, "export_bytes", binary)
    if metadata > MAX_METADATA or binary > MAX_BINARY:
        raise VelaError(at, "Node.js message exceeds the transfer size limit", "E_NODE")


def metadata(vm, at, request):
    # A shared subtree can occur many times. Bound the expanded JSON before
    # joining it, including expansion from escaping and UTF-8 encoding.
    result = bytearray()
    encoder = json.JSONEncoder(ensure_ascii=False, separators=(",", ":"))
    for chunk in encoder.iterencode(request):
        data = chunk.encode("utf-8", "backslashreplace")
        check_sizes(vm, at, len(result) + len(data), 0)
        result.extend(data)
    vm.charge(at, 1 + len(result) // 64, len(result))
    return result


class Values:
    """Tag containers so no user property can be mistaken for a binary slot."""

    def __init__(self, vm, at):
        self.vm, self.at = vm, at
        self.count = self.characters = 0
        self.active = set()
        self.parts = []
        self.byte_length = 0

    @property
    def binary(self):
        # A single immutable payload can be sent directly, and several
        # slots need only one allocation for the concatenated frame.
        return b"".join(self.parts)

    def visit(self):
        self.vm.charge(self.at)
        self.count += 1
        if self.count > MAX_VALUES:
            raise VelaError(self.at, "Too many values in Node.js message", "E_NODE")

    def container(self, depth, size):
        if depth >= self.vm.limits.depth:
            raise self.vm.exceeded(self.at, "depth", depth + 1)
        if depth >= MAX_DEPTH:
            raise VelaError(self.at, "Node.js value nested too deeply", "E_NODE")
        self.vm.capacity(size, self.at, size)
        self.vm.charge(self.at, size=80)

    def string(self, value):
        # Check repeated references before vm.string normalizes and copies
        # non-ASCII text. The exact encoded length is checked in metadata().
        self.characters += len(value)
        check_sizes(self.vm, self.at, self.characters, 0)
        return self.vm.string(value, self.at)

    def key(self, key):
        if type(key) is not str or key == "__proto__":
            raise VelaError(self.at, "Invalid Node.js object property name", "E_NODE")
        return self.string(key)

    def encode(self, value, depth=0):
        self.visit()
        if value is None or type(value) is bool:
            return value
        if type(value) is str:
            return self.string(value)
        if type(value) is float:
            if not math.isfinite(value):
                raise VelaError(self.at, "Node.js requires finite numbers", "E_NODE")
            return ["z"] if value == 0 and negative(value) else value
        if isinstance(value, (Bytes, TypedArray)):
            if isinstance(value, TypedArray):
                self.vm.capacity(len(value), self.at, 0)
                tag, raw = value.kind, value.data
            else:
                tag, raw = "b", value
            size = len(raw)
            self.byte_length += size
            check_sizes(self.vm, self.at, 0, self.byte_length)
            self.vm.charge(self.at, 1 + size // 64, size)
            if raw:
                self.parts.append(raw)
            return [tag, size]
        if type(value) not in (list, dict):
            kind = self.vm.type_of(value)
            raise VelaError(self.at, f"Unsupported Node.js argument of type {kind}", "E_NODE")
        if id(value) in self.active:
            raise VelaError(self.at, "Circular Node.js argument", "E_NODE")
        self.container(depth, len(value))
        self.active.add(id(value))
        if type(value) is list:
            result = ["a", [self.encode(item, depth + 1) for item in value]]
        else:
            fields = {self.key(k): self.encode(v, depth + 1) for k, v in value.items()}
            if len(fields) != len(value):
                raise VelaError(self.at, "Duplicate Node.js object property name", "E_NODE")
            result = ["o", list(fields.items())]
        self.active.remove(id(value))
        return result

    def decode(self, value, binary):
        # Binary slots are concatenated in traversal order. The list of
        # key-value pairs preserves that order even for JS integer keys.
        remaining = memoryview(binary)

        def read(item, depth):
            nonlocal remaining
            self.visit()
            if item is None or type(item) is bool:
                return item
            if type(item) is str:
                return self.string(item)
            if type(item) in (float, int) and math.isfinite(item):
                return float(item)
            if item == ["z"]:
                return -0.0
            if type(item) is not list or len(item) != 2 or type(item[0]) is not str:
                raise ValueError("invalid Node.js value")
            tag, data = item
            if tag == "b" or tag in WIDTHS:
                width = WIDTHS.get(tag, 1)
                if type(data) is not int or not 0 <= data <= len(remaining) or data % width:
                    raise ValueError("invalid binary length")
                chunk = remaining[:data]
                remaining = remaining[data:]
                if tag == "b":
                    self.vm.charge(self.at, 1 + data // 64, data)
                    return from_buffer(chunk)
                count = data // width
                # Packed elements consume their actual width, with one
                # array header shared by the whole view.
                self.vm.capacity(count, self.at, 0)
                self.vm.charge(self.at, count, data + 80)
                result = TypedArray(tag, bytes(chunk))
                if tag in ("f", "d") and not all(map(math.isfinite, result.view)):
                    raise VelaError(self.at, "Node.js requires finite numbers", "E_NODE")
                return result
            if type(data) is not list or tag not in ("a", "o"):
                raise ValueError("invalid Node.js container")
            self.container(depth, len(data))
            if tag == "a":
                return [read(v, depth + 1) for v in data]
            result = {}
            for pair in data:
                if type(pair) is not list or len(pair) != 2:
                    raise ValueError("invalid Node.js object entry")
                key = self.key(pair[0])
                if key in result:
                    raise ValueError("duplicate Node.js key")
                result[key] = read(pair[1], depth + 1)
            return result

        result = read(value, 0)
        if remaining:
            raise ValueError("unused Node.js binary data")
        return result
