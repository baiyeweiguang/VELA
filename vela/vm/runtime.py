"""Interpreter for the closed set of data, functions and built-ins in VELA."""

from __future__ import annotations

import math
import secrets
from dataclasses import dataclass
from io import StringIO

from ..common.errors import VelaError
from ..svg.geometry_api import matrix_product
from ..svg.matrix import Matrix
from ..syntax.parser import Block, Expr, binding_names, run_blocks
from .binary import Bytes, TypedArray
from .builtins import GLOBALS, Collection, Cursor, Library, Native, index_of, nullish
from .values import (
    UNDEFINED,
    UNSET,
    arithmetic,
    decimal,
    equal,
    int32,
    normalize,
    number,
    splitmix64,
    truth,
    utf16,
)


# Only the CLI and human-readable diagnostics use the M suffix.
BUDGET_M = {"steps": 1_000_000, "allocation": 1024**2}


@dataclass(frozen=True)
class Limits:
    steps: int = 200 * BUDGET_M["steps"]
    depth: int = 256
    array: int = 1_000_000
    string: int = 8_000_000
    nodes: int = 100_000
    output: int = 32 * 1024**2
    allocation: int = 4096 * BUDGET_M["allocation"]
    audio_events: int = 100_000
    audio_samples: int = 48_000 * 600
    audio_frames: int = 48_000 * 300
    export_bytes: int = 128 * 1024**2
    modules: int = 256
    module_depth: int = 64
    source_bytes: int = 32 * 1024**2


@dataclass
class Cell:
    value: object = UNSET
    writable: bool = False


class Env(dict):
    observe = None

    def __init__(self, parent=None):
        super().__init__()
        self.parent = parent

    def resolve(self, name, at, *, allow_missing=False):
        current = self
        while current is not None:
            if current.observe is not None:
                current.observe(name)
            if name in current:
                cell = current[name]
                if cell.value is UNSET:
                    raise VelaError(at, f"{name} has not been initialized", "E_UNINITIALIZED")
                return cell
            current = current.parent
        if allow_missing:
            return None
        code = "E_UNSUPPORTED" if name in ("Date", "eval", "Function", "Promise") else "E_NAME"
        if name in ("noise", "mdct"):
            raise VelaError(at, f'Import {name} first with import {{{name}}} from "std:audio";', code)
        raise VelaError(at, f"Undefined name {name}", code)


@dataclass(eq=False)
class Closure:
    name: str
    params: list
    body: Block | Expr
    env: Env
    macro: bool = False
    scope: dict | None = None

    # Shared by both VM dispatchers. The first write creates per-closure
    # state: a warm-up count, a numeric plan, or None for direct VM calls.
    _numeric = 0


class ShortCircuit(Exception):
    """Exit the current contiguous optional chain without evaluating its suffix."""


class Jump(Exception):
    def __init__(self, kind, value=UNDEFINED):
        self.kind = kind
        self.value = value


RANDOM_ALGORITHM = "splitmix64-v1"


def validate_seed(seed):
    if type(seed) is not int or not 0 <= seed < 2**53:
        raise ValueError("seed must be an integer from 0 to 9007199254740991")
    return seed


def budget_text(metric, value):
    unit = BUDGET_M.get(metric)
    if unit and value >= unit and value % unit == 0:
        return f"{value // unit}M"
    return str(value)


def budget_error(at, metric, used, limit):
    flag = "--max-" + metric.replace("_", "-")
    counts = f"used {budget_text(metric, used)}, limit {budget_text(metric, limit)}"
    error = VelaError(at, f"Budget exceeded for {metric}, {counts} ({flag})", "E_BUDGET")
    error.details["budget"] = {"metric": metric, "used": used, "limit": limit, "option": flag}
    return error


class Runtime(Library):
    initializing_module = False
    numeric_call = None
    numeric_extensions = {}
    native_sincos = None

    @staticmethod
    def is_callable(value):
        return isinstance(value, (Closure, Native)) and not (
            isinstance(value, Closure)
            and value.macro
            or isinstance(value, Native)
            and value.name in (
                "Object", "Map", "Set", "Array", "Math", "JSON", "camera", "Path2D"
            )
        )

    def require_callback(self, value, at):
        if not self.is_callable(value):
            raise VelaError(at, "Expected a compile-time function as the callback", "E_TYPE")

    @staticmethod
    def type_of(value):
        if value is UNDEFINED:
            return "undefined"
        if isinstance(value, bool):
            return "boolean"
        if isinstance(value, float):
            return "number"
        if isinstance(value, str):
            return "string"
        if isinstance(value, Closure) or (
            isinstance(value, Native) and value.name not in ("Math", "JSON", "camera")
        ):
            return "function"
        return "object"

    def __init__(self, limits=None, cancel=None, seed=None):
        self.limits = limits or Limits()
        self.cancel = cancel
        self.seed = None if seed is None else validate_seed(seed)
        self.active_seed = self.seed
        self.random_position = 0
        self.random_calls = 0
        self.steps = self.allocated = 0
        self.stack = []
        self.globals = Env()
        self.globals.update({key: Cell(value) for key, value in GLOBALS.items()})

    def reset_random(self, seed):
        if self.initializing_module:
            at = self.stack[-1][1] if self.stack else 0
            raise VelaError(at, "Cannot reset the random sequence during module initialization", "E_MODULE")
        # The initial seed is the replay key for the whole compilation.
        # A source directive can restart the stream without resetting budgets.
        if self.seed is None:
            self.seed = seed
        self.active_seed = self.seed if seed is None else seed
        self.random_position = 0

    def random_number(self):
        # Only a program that actually samples needs an automatic seed.
        # Keep the seed exactly representable in a JSON Number.
        if self.seed is None:
            self.reset_random(secrets.randbits(53))
        self.random_calls += 1
        self.random_position += 1
        return splitmix64(self.random_position, self.active_seed)

    def capture(self, error, env):
        # Only numeric bindings, bounded even during deep stack unwinding.
        # Inner names win. Do not serialize texts, objects or closures.
        values = error.details.get("bindings", {})
        for _ in range(12):
            if env is None or env is self.globals or len(values) >= 12:
                break
            for key, cell in env.items():
                v = cell.value
                if isinstance(key, str) and isinstance(v, float):
                    values.setdefault(key, v if math.isfinite(v) else decimal(v))
                    if len(values) == 12:
                        break
            env = env.parent
        if values:
            error.details["bindings"] = values

    def exceeded(self, at, metric, used):
        return budget_error(at, metric, used, getattr(self.limits, metric))

    def charge(self, at, steps=1, size=0):
        self.steps += steps
        self.allocated += size
        if self.steps > self.limits.steps:
            raise self.exceeded(at, "steps", self.steps)
        if self.allocated > self.limits.allocation:
            raise self.exceeded(at, "allocation", self.allocated)
        if self.cancel is not None and self.cancel():
            raise VelaError(at, "Compilation canceled", "E_BUDGET")

    def capacity(self, n, at, added=1):
        if n > self.limits.array:
            raise self.exceeded(at, "array", n)
        self.charge(at, added, 32 * added)

    def string(self, s, at):
        self.charge(at, 1 + len(s) // 64, 4 * len(s))
        if (
            len(s) > self.limits.string
            or not s.isascii()
            and len(utf16(s)) > 2 * self.limits.string
        ):
            raise self.exceeded(at, "string", len(s) if s.isascii() else len(utf16(s)) // 2)
        return normalize(s)

    def build_string(self, pieces, at):
        # Bound growing output before copying the next piece into the buffer.
        result = StringIO()
        length = 0
        for piece in pieces:
            length += len(piece) if piece.isascii() else len(utf16(piece)) // 2
            if length > self.limits.string:
                raise self.exceeded(at, "string", length)
            self.charge(at, 1 + len(piece) // 64, 4 * len(piece))
            result.write(piece)
        return self.string(result.getvalue(), at)

    def join(self, items, sep, at, seen=None):
        seen = set() if seen is None else seen
        if id(items) in seen:
            return ""
        seen.add(id(items))
        self.charge(at, len(items), len(items) * 8)
        length = (len(sep) if sep.isascii() else len(utf16(sep)) // 2) * max(0, len(items) - 1)
        parts = []
        for v in items:
            part = "" if v is UNDEFINED or v is None else self.text(v, at, seen)
            length += len(part) if part.isascii() else len(utf16(part)) // 2
            if length > self.limits.string:
                raise self.exceeded(at, "string", length)
            parts.append(part)
        seen.remove(id(items))
        return self.string(sep.join(parts), at)

    def text(self, v, at, seen=None):
        if isinstance(v, str):
            return v
        if isinstance(v, float):
            return decimal(v)
        if v is UNDEFINED:
            return "undefined"
        if v is None:
            return "null"
        if isinstance(v, bool):
            return "true" if v else "false"
        if isinstance(v, list):
            return self.join(v, ",", at, seen)
        if isinstance(v, dict):
            return "[object Object]"
        if isinstance(v, Collection):
            return "[object " + v.name + "]"
        if isinstance(v, (Bytes, TypedArray)):
            raise VelaError(at, "Cannot convert binary data to text", "E_TYPE")
        raise VelaError(at, "Cannot convert functions or standard objects to text", "E_UNSUPPORTED")

    def primitive(self, v, at):
        return self.text(v, at) if isinstance(v, (dict, list, Collection)) else v

    def numeric(self, v, at):
        if isinstance(v, (Bytes, TypedArray)):
            raise VelaError(at, "Cannot convert binary data to a number", "E_TYPE")
        if isinstance(v, str):
            self.charge(at, 1 + len(v) // 64)
        return number(self.primitive(v, at))

    def binary(self, op, x, y, at):
        if op in ("===", "!=="):
            return equal(x, y) == (op == "===")
        if isinstance(x, Matrix) or isinstance(y, Matrix):
            if op == "*":
                return matrix_product(self, x, y, at)
            raise VelaError(at, f"Matrices do not support operator {op}", "E_TYPE")
        a, b = self.primitive(x, at), self.primitive(y, at)
        if op == "+" and (isinstance(a, str) or isinstance(b, str)):
            return self.string(self.text(a, at) + self.text(b, at), at)
        if op in ("<", "<=", ">", ">="):
            if isinstance(a, str) and isinstance(b, str):
                self.charge(at, 1 + (len(a) + len(b)) // 64)
                a, b = utf16(a), utf16(b)
            else:
                a, b = self.numeric(a, at), self.numeric(b, at)
            return {"<": a < b, ">": a > b, "<=": a <= b, ">=": a >= b}[op]
        return arithmetic(op, self.numeric(a, at), self.numeric(b, at))

    def address(self, node, env):
        if node.kind == "id":
            return env.resolve(node.args[0], node.at), None
        obj, prop = node.args
        value = self.eval(obj, env)
        if node.kind == "optional_get" and nullish(value):
            raise ShortCircuit
        return value, self.property_key(self.eval(prop, env), node.at)

    def property_key(self, value, at):
        key = self.text(value, at)
        self.charge(at, 1 + len(key) // 64)
        if key == "__proto__":
            raise VelaError(at, "Prototype operations are unsupported", "E_UNSUPPORTED")
        return key

    def get(self, ref, at, allow_macro=False):
        v, key = ref
        if key is None:
            if isinstance(v.value, Closure) and v.value.macro and not allow_macro:
                raise VelaError(at, "Macros can only be called as statements inside visual blocks", "E_MACRO_CONTEXT")
            return v.value
        if isinstance(v, dict):
            return v.get(key, UNDEFINED)
        if isinstance(v, Bytes):
            if key == "byteLength":
                return float(len(v))
            raise VelaError(at, "Bytes support only the byteLength property", "E_TYPE")
        if isinstance(v, TypedArray) and key == "byteLength":
            return float(len(v.data))
        method = self.method(v, key)
        if method is not UNSET:
            return method
        if isinstance(v, (list, str, TypedArray)):
            i = index_of(key)
            if key == "length" or i is not None:
                if isinstance(v, str) and not v.isascii():
                    self.charge(at, 1 + len(v) // 64)
                    buf = utf16(v)
                    if key == "length":
                        return float(len(buf) // 2)
                    return (
                        buf[i * 2 : i * 2 + 2].decode("utf-16-be", "surrogatepass")
                        if 2 * i < len(buf)
                        else UNDEFINED
                    )
                if key == "length":
                    return float(len(v))
                return v[i] if i < len(v) else UNDEFINED
            if key.startswith("-") and key[1:].isdigit():
                return UNDEFINED
        if v is None or v is UNDEFINED:
            raise VelaError(at, "Cannot read a property of null or undefined", "E_TYPE")
        raise VelaError(at, f"Unsupported property or method {key!r}", "E_UNSUPPORTED")

    def put(self, ref, val, at):
        v, key = ref
        if key is None:
            if not v.writable:
                raise VelaError(at, "Cannot reassign a const, function, macro or built-in binding", "E_TYPE")
            v.value = val
        elif isinstance(v, dict):
            if key not in v:
                self.capacity(len(v) + 1, at)
            v[key] = val
        elif isinstance(v, (Bytes, TypedArray)):
            raise VelaError(at, "Binary data is immutable", "E_TYPE")
        elif isinstance(v, list) and (i := index_of(key)) is not None and i <= len(v):
            if i == len(v):
                self.capacity(i + 1, at)
                v.append(val)
            else:
                v[i] = val
        else:
            raise VelaError(at, "Only plain object properties and dense array indices are writable", "E_UNSUPPORTED")
        return val

    def extend_sequence(self, out, value, at):
        if isinstance(value, (list, str, TypedArray)):
            self.capacity(len(out) + len(value), at, len(value))
            out.extend(value)
        else:
            for item in self.iterable(value, at):
                self.capacity(len(out) + 1, at)
                out.append(item)

    def arguments(self, params, env):
        # Preserve the budget of ordinary calls. For spread calls, bound the
        # entire expanded list and copy each spread before evaluating later args.
        if not any(arg.kind == "spread" for arg in params):
            return [self.eval(arg, env) for arg in params]
        out = []
        for arg in params:
            if arg.kind == "spread":
                self.extend_sequence(out, self.eval(arg.args[0], env), arg.at)
            else:
                self.capacity(len(out) + 1, arg.at)
                out.append(self.eval(arg, env))
        return out

    def spread_object(self, out, value, at):
        if value is None or value is UNDEFINED or isinstance(value, (bool, float)):
            return
        if isinstance(value, dict):
            self.capacity(len(out) + len(value), at, len(value))
            out.update(value)
        elif isinstance(value, (list, str, TypedArray, Collection, Cursor)):
            for k, v in self.own_items(value, at):
                self.capacity(len(out) + int(k not in out), at)
                out[k] = v
        else:
            raise VelaError(at, "Object spread requires data", "E_TYPE")

    def collection(self, node, env):
        at = node.at
        obj = node.kind == "object"
        out = {} if obj else []
        self.charge(at, size=80)
        for kind, key, item in node.args[0]:
            if isinstance(key, Expr):
                key = self.property_key(self.eval(key, env), key.at)
            value = self.eval(item, env)
            if kind == "spread":
                if obj:
                    self.spread_object(out, value, at)
                else:
                    self.extend_sequence(out, value, at)
            elif obj:
                self.capacity(len(out) + int(key not in out), at)
                out[key] = value
            else:
                self.capacity(len(out) + 1, at)
                out.append(value)
        return out

    def callee(self, node, env, allow_macro):
        # Parentheses end optional short-circuiting, but a reference such as
        # (xs?.slice) still carries its receiver into the following call.
        while node.kind == "group":
            node = node.args[0]
        if node.kind == "chain":
            try:
                return self.callee(node.args[0], env, allow_macro)
            except ShortCircuit:
                return UNDEFINED, None
        if node.kind in ("id", "get", "optional_get"):
            ref = self.address(node, env)
            return self.get(ref, node.at, allow_macro=allow_macro), ref[0]
        return self.eval(node, env), None

    def eval(self, node, env, sink=None):
        kind, at, args = node.kind, node.at, node.args
        self.charge(at)
        if kind == "str":
            return self.string(args[0], at)
        if kind == "const":
            return args[0]
        if kind == "group":
            return self.eval(args[0], env)
        if kind == "template":
            parts = [x if isinstance(x, str) else self.text(self.eval(x, env), at) for x in args[0]]
            return self.join(parts, "", at)
        if kind == "chain":
            try:
                return self.eval(args[0], env, sink)
            except ShortCircuit:
                return UNDEFINED
        if kind == "new":
            name, params = args
            if env.resolve(name, at).value is not GLOBALS[name]:
                raise VelaError(at, "new supports only built-in constructors", "E_UNSUPPORTED")
            return self.construct(name, self.arguments(params, env), at)
        if kind in ("id", "get", "optional_get"):
            return self.get(self.address(node, env), at)
        if kind in ("object", "array"):
            return self.collection(node, env)
        if kind == "choose":
            return self.eval(args[1] if truth(self.eval(args[0], env)) else args[2], env)
        if kind == "unary":
            if args[0] == "typeof":
                operand = args[1]
                while operand.kind == "group":
                    operand = operand.args[0]
                # Only an unbound identifier is special. A binding in its
                # temporal dead zone or a failing member access still throws.
                if operand.kind == "id":
                    cell = env.resolve(operand.args[0], operand.at, allow_missing=True)
                    if cell is None:
                        return "undefined"
                    return self.type_of(self.get((cell, None), operand.at))
                return self.type_of(self.eval(operand, env))
            value = self.eval(args[1], env)
            if args[0] == "!":
                return not truth(value)
            n = self.numeric(value, at)
            if args[0] == "~":
                return float(~int32(n))
            return -n if args[0] == "-" else n
        if kind == "binary":
            op, left, right = args
            x = self.eval(left, env)
            if op == "??":
                return self.eval(right, env) if nullish(x) else x
            if op in ("&&", "||"):
                return self.eval(right, env) if truth(x) == (op == "&&") else x
            return self.binary(op, x, self.eval(right, env), at)
        if kind in ("assign", "update"):
            op, target, rhs = args
            if target.kind in ("p_array", "p_object"):
                value = self.eval(rhs, env)
                self.bind(target, value, env, assign=True)
                return value
            ref = self.address(target, env)
            if kind == "update":
                old = self.numeric(self.get(ref, at), at)
                new = self.put(ref, old + (1 if op == "++" else -1), at)
                return new if rhs else old
            if op == "=":
                return self.put(ref, self.eval(rhs, env), at)
            old = self.get(ref, at)
            if op in ("&&=", "||=", "??="):
                update = nullish(old) if op == "??=" else truth(old) == (op == "&&=")
                return self.put(ref, self.eval(rhs, env), at) if update else old
            return self.put(ref, self.binary(op[:-1], old, self.eval(rhs, env), at), at)
        if kind == "lambda":
            self.charge(at, size=128)
            name = args[0]
            captured = Env(env) if name else env
            fn = Closure(*args, captured)
            if name:
                captured[name] = Cell(fn)
            return fn
        if kind in ("call", "optional_call"):
            callee, params = args
            fn, receiver = self.callee(callee, env, sink is not None)
            if kind == "optional_call" and nullish(fn):
                raise ShortCircuit
            args = self.arguments(params, env)
            if self.numeric_call and isinstance(fn, Closure):
                result = self.numeric_call(self, fn, args, at)
                if result is not None:
                    return result
            return self.call(fn, args, at, receiver, sink)
        raise VelaError(at, f"Cannot evaluate expression {kind}", "E_UNSUPPORTED")

    def binding_target(self, pattern, env, assign):
        # In a destructuring assignment evaluate a member target only once,
        # before advancing the iterator or reading the property's value.
        if assign:
            if pattern.kind in ("default", "rest"):
                pattern = pattern.args[0]
            if pattern.kind in ("id", "get"):
                return self.address(pattern, env)

    def bind(self, pattern, value, env, assign=False, ref=None):
        kind, at, args = pattern.kind, pattern.at, pattern.args
        if kind in ("id", "get"):
            if assign:
                self.put(ref, value, at)
            else:
                env[args[0]].value = value
            return
        self.charge(at)
        if kind == "default":
            if value is UNDEFINED:
                value = self.eval(args[1], env)
            self.bind(args[0], value, env, assign, ref)
        elif kind == "p_array":
            values = self.iterable(value, at)
            for item in args[0]:
                if item is None:
                    self.charge(at)
                    next(values, UNDEFINED)
                    continue
                target = self.binding_target(item, env, assign)
                if item.kind == "rest":
                    rest = []
                    for x in values:
                        self.capacity(len(rest) + 1, item.at)
                        rest.append(x)
                    self.bind(item.args[0], rest, env, assign, target)
                else:
                    self.bind(item, next(values, UNDEFINED), env, assign, target)
        elif kind == "p_object":
            if nullish(value):
                raise VelaError(at, "Cannot destructure null or undefined", "E_TYPE")
            used = set()
            for key, item in args[0]:
                if isinstance(key, Expr):
                    key = self.property_key(self.eval(key, env), key.at)
                target = self.binding_target(item, env, assign)
                if item.kind == "rest":
                    rest = {}
                    for k, v in self.own_items(value, item.at):
                        if k not in used:
                            self.capacity(len(rest) + 1, item.at)
                            rest[k] = v
                    self.bind(item.args[0], rest, env, assign, target)
                else:
                    used.add(key)
                    self.bind(item, self.get((value, key), item.at), env, assign, target)
        else:
            raise VelaError(at, "Invalid destructuring target")

    def call(self, fn, args, at, receiver=None, sink=None):
        self.charge(at, size=64)
        if not isinstance(fn, (Native, Closure)):
            raise VelaError(at, "Call target is not a function", "E_TYPE")
        if len(self.stack) >= self.limits.depth:
            raise self.exceeded(at, "depth", len(self.stack) + 1)
        self.stack.append((fn.name or "<lambda>", at))
        try:
            if isinstance(fn, Native):
                return self.native(fn.name, args, receiver, at)
            local = Env(fn.env)
            self.charge(at, size=128)
            for param in fn.params:
                for name in binding_names(param):
                    self.charge(param.at, size=80)
                    local[name] = Cell(UNSET, True)
            for i, param in enumerate(fn.params):
                if param.kind == "rest":
                    n = max(0, len(args) - i)
                    self.capacity(n, param.at, n)
                    self.bind(param.args[0], args[i:], local)
                else:
                    self.bind(param, args[i] if i < len(args) else UNDEFINED, local)
            if fn.macro:
                if sink is None:
                    raise VelaError(at, "Macros can only be called inside visual blocks", "E_MACRO_CONTEXT")
                self.expand(fn, local, sink, at)
                return UNDEFINED
            if isinstance(fn.body, Expr):
                try:
                    return self.eval(fn.body, local)
                except VelaError as exc:
                    self.capture(exc, local)
                    raise
            try:
                self.execute(fn.body, local, None)
            except Jump as jump:
                if jump.kind != "return":
                    raise VelaError(at, "Control flow cannot cross a function boundary", "E_CONTROL_FLOW")
                return jump.value
            return UNDEFINED
        except VelaError as exc:
            if not exc.stack:
                exc.stack = tuple(self.stack)
            raise
        finally:
            self.stack.pop()

    def scope(self, block, parent):
        env = Env(parent)
        self.charge(block.code[0].at if block.code else 0, size=96 + 96 * len(block.bindings))
        for name, decl in block.bindings.items():
            value = Closure(*decl.args, env) if decl.kind == "function" else UNSET
            env[name] = Cell(value, decl.kind == "let")
        return env

    def execute(self, block, parent, sink):
        run_blocks(self.execute_block(block, parent, sink))

    def execute_block(self, block, parent, sink):
        env = self.scope(block, parent)
        try:
            for stmt in block.code:
                yield from self.statement(stmt, env, sink)
        except VelaError as exc:
            self.capture(exc, env)
            raise

    def statement(self, stmt, env, sink):
        kind, at, args = stmt.kind, stmt.at, stmt.args
        self.charge(at)
        if kind == "function":
            return
        if kind in ("let", "const"):
            if len(args) > 1:
                self.charge(at, len(args) - 1)
            for pattern, init in args:
                self.bind(pattern, self.eval(init, env) if init else UNDEFINED, env)
        elif kind == "seed":
            seed = None
            if args:
                value = self.eval(args[0], env)
                if not isinstance(value, float) or not value.is_integer():
                    raise VelaError(args[0].at, "!seed requires a finite integer", "E_TYPE")
                try:
                    seed = validate_seed(int(value))
                except ValueError as error:
                    raise VelaError(args[0].at, str(error), "E_TYPE") from None
            self.reset_random(seed)
        elif kind == "macro":
            env[args[0]].value = Closure(*args, env, True, sink.lexical)
        elif kind == "expr":
            self.eval(args[0], env, sink)
        elif kind in ("break", "continue", "return"):
            raise Jump(kind, self.eval(args[0], env) if args else UNDEFINED)
        elif kind == "block":
            yield self.execute_block(args[0], env, sink)
        elif kind == "if":
            branch = args[1] if truth(self.eval(args[0], env)) else args[2]
            if branch:
                yield self.execute_block(branch, env, sink)
        elif kind == "switch":
            value = self.eval(args[0], env)
            cases, body = args[1:]
            local = self.scope(body, env)
            start = len(body.code)
            for test, index in cases:
                if test is None:
                    start = index
                elif equal(value, self.eval(test, local)):
                    start = index
                    break
            try:
                for i in range(start, len(body.code)):
                    yield self.statement(body.code[i], local, sink)
            except Jump as jump:
                if jump.kind != "break":
                    raise
        elif kind == "loop":
            yield from self.loop(stmt, env, sink)
        else:
            yield from self.emit(stmt, env, sink)
            return
        if sink is not None and sink.visible:
            self.event("computed", kind, at)

    def loop(self, stmt, parent, sink):
        kind, init, cond, update, body = stmt.args
        at = stmt.at
        env = Env(parent)
        names = ()
        if init:
            if init.kind != "expr":
                names = tuple(binding_names(init))
                for name in names:
                    env[name] = Cell(UNSET, init.kind == "let")
            if kind != "of":
                yield from self.statement(init, env, sink)
        per_iteration = bool(names) and kind == "for" and init.kind == "let"
        if per_iteration:
            # Closures in the initializer keep the initial environment.
            env = self.next_iteration(env, names, at)
        if kind == "of":
            iterator = self.iterable(self.eval(cond, env), at)
        index = 0
        while True:
            self.charge(at)
            if kind == "of":
                x = next(iterator, UNSET)
                if x is UNSET:
                    break
                env = Env(parent)
                self.charge(at, size=96 + 80 * len(names))
                for name in names:
                    env[name] = Cell(UNSET, init.kind == "let")
                self.bind(init.args[0][0], x, env)
            elif kind != "do" and cond and not truth(self.eval(cond, env)):
                break
            batch = None
            if sink is not None:
                batch = sink.iteration(at, index, env, names)
                index += 1
            control = None
            try:
                yield self.execute_block(body, env, batch)
            except Jump as jump:
                control = jump
            if control and control.kind == "return":
                if batch:
                    self.commit(sink, batch, "iteration", at)
                raise control
            if not control or control.kind != "break":
                if per_iteration:
                    env = self.next_iteration(env, names, at)
                if update:
                    for expr in update:
                        self.eval(expr, env)
            stop = control and control.kind == "break"
            if kind == "do" and not stop:
                stop = not truth(self.eval(cond, env))
            if batch:
                self.commit(sink, batch, "iteration", at)
            if stop:
                break

    def next_iteration(self, previous, names, at):
        self.charge(at, size=96 + 80 * len(names))
        env = Env(previous.parent)
        for name in names:
            env[name] = Cell(previous[name].value, True)
        return env
