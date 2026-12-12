"""Interpreter for the closed set of data, functions and built-ins in VELA."""

from __future__ import annotations

import math
import re
from dataclasses import dataclass

from .model import VelaError
from .parser import Block, Expr
from .values import (
    INF,
    MATH,
    NAN,
    UNDEFINED,
    UNSET,
    arithmetic,
    decimal,
    equal,
    fixed,
    math_call,
    normalize,
    number,
    truth,
    utf16,
)


@dataclass(frozen=True)
class Limits:
    steps: int = 5_000_000
    depth: int = 256
    array: int = 1_000_000
    string: int = 8_000_000
    nodes: int = 100_000
    output: int = 32 * 1024**2
    allocation: int = 256 * 1024**2


@dataclass
class Cell:
    value: object = UNSET
    writable: bool = False


class Env(dict):
    def __init__(self, parent=None):
        super().__init__()
        self.parent = parent

    def resolve(self, name, at):
        current = self
        while current is not None:
            if name in current:
                cell = current[name]
                if cell.value is UNSET:
                    raise VelaError(at, f"{name} 尚未初始化", "E_UNINITIALIZED")
                return cell
            current = current.parent
        code = "E_UNSUPPORTED" if name in ("Date", "eval", "Function", "Promise") else "E_NAME"
        raise VelaError(at, f"未定义的名称 {name}", code)


@dataclass(eq=False)
class Closure:
    name: str
    params: list
    body: Block | Expr
    env: Env
    macro: bool = False
    scope: dict | None = None


@dataclass(frozen=True)
class Native:
    name: str


class Jump(Exception):
    def __init__(self, kind, value=UNDEFINED):
        self.kind = kind
        self.value = value


GLOBALS = {name: Native(name) for name in ("String", "Number", "Math")}
GLOBALS.update({"undefined": UNDEFINED, "Infinity": INF, "NaN": NAN})
METHODS = {
    name: Native(name)
    for name in MATH | {"isFinite", "toFixed", "toString", "slice", "map", "push", "pop", "join"}
}
INDEX = re.compile(r"(?:0|[1-9][0-9]*)")


def index_of(key):
    if len(key) < 11 and INDEX.fullmatch(key):
        return int(key)
    return None


class Runtime:
    def __init__(self, limits=None, cancel=None):
        self.limits = limits or Limits()
        self.cancel = cancel
        self.steps = self.allocated = 0
        self.stack = []
        self.globals = Env()
        self.globals.update({key: Cell(value) for key, value in GLOBALS.items()})

    def charge(self, at, steps=1, size=0):
        self.steps += steps
        self.allocated += size
        if self.steps > self.limits.steps or self.allocated > self.limits.allocation:
            raise VelaError(at, "超出执行步数或累计分配预算", "E_BUDGET")
        if self.cancel is not None and self.cancel():
            raise VelaError(at, "已取消编译", "E_BUDGET")

    def capacity(self, n, at, added=1):
        if n > self.limits.array:
            raise VelaError(at, "数组或对象过长", "E_BUDGET")
        self.charge(at, added, 32 * added)

    def string(self, s, at):
        self.charge(at, 1 + len(s) // 64, 4 * len(s))
        if len(s) > self.limits.string or not s.isascii() and len(utf16(s)) > 2 * self.limits.string:
            raise VelaError(at, "字符串过长", "E_BUDGET")
        return normalize(s)

    def join(self, items, sep, at, seen=None):
        seen = set() if seen is None else seen
        if id(items) in seen:
            return ""
        seen.add(id(items))
        self.charge(at, len(items), len(items) * 8)
        length = len(sep) * max(0, len(items) - 1)
        parts = []
        for v in items:
            part = "" if v is UNDEFINED or v is None else self.text(v, at, seen)
            length += len(part)
            if length > self.limits.string:
                raise VelaError(at, "拼接结果过长", "E_BUDGET")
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
        raise VelaError(at, "不支持把函数或标准对象转换为文本", "E_UNSUPPORTED")

    def primitive(self, v, at):
        return self.text(v, at) if isinstance(v, (dict, list)) else v

    def numeric(self, v, at):
        if isinstance(v, str):
            self.charge(at, 1 + len(v) // 64)
        return number(self.primitive(v, at))

    def binary(self, op, x, y, at):
        if op in ("===", "!=="):
            return equal(x, y) == (op == "===")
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
        key = self.text(self.eval(prop, env), node.at)
        self.charge(node.at, 1 + len(key) // 64)
        if key == "__proto__":
            raise VelaError(node.at, "不支持原型操作", "E_UNSUPPORTED")
        return value, key

    def get(self, ref, at, allow_macro=False):
        v, key = ref
        if key is None:
            if isinstance(v.value, Closure) and v.value.macro and not allow_macro:
                raise VelaError(at, "宏只能在视觉块中作为语句调用", "E_MACRO_CONTEXT")
            return v.value
        if isinstance(v, dict):
            return v.get(key, UNDEFINED)
        if v is GLOBALS["Math"]:
            if key in ("PI", "E"):
                return math.pi if key == "PI" else math.e
            if key in MATH:
                return METHODS[key]
        if v is GLOBALS["Number"] and key == "isFinite":
            return METHODS[key]
        if isinstance(v, float) and key in ("toFixed", "toString"):
            return METHODS[key]
        if isinstance(v, (list, str)):
            if isinstance(v, list) and key in ("push", "pop", "join", "map", "slice"):
                return METHODS[key]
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
            raise VelaError(at, "无法读取空值的属性", "E_TYPE")
        raise VelaError(at, f"不支持属性或方法 {key!r}", "E_UNSUPPORTED")

    def put(self, ref, val, at):
        v, key = ref
        if key is None:
            if not v.writable:
                raise VelaError(at, "不能重新赋值 const、函数、宏或内置绑定", "E_TYPE")
            v.value = val
        elif isinstance(v, dict):
            if key not in v:
                self.capacity(len(v) + 1, at)
            v[key] = val
        elif isinstance(v, list) and (i := index_of(key)) is not None and i <= len(v):
            if i == len(v):
                self.capacity(i + 1, at)
                v.append(val)
            else:
                v[i] = val
        else:
            raise VelaError(at, "只允许写入普通对象或密集数组下标", "E_UNSUPPORTED")
        return val

    def collection(self, node, env):
        at = node.at
        obj = node.kind == "object"
        out = {} if obj else []
        self.charge(at, size=80)
        for kind, key, item in node.args[0]:
            value = self.eval(item, env)
            if kind == "spread":
                if obj:
                    if value is None or value is UNDEFINED or isinstance(value, (bool, float)):
                        continue
                    if isinstance(value, dict):
                        self.capacity(len(out) + len(value), at, len(value))
                        out.update(value)
                    elif isinstance(value, (list, str)):
                        n = int(self.get((value, "length"), at))
                        self.capacity(len(out) + n, at, n)
                        for i in range(n):
                            out[str(i)] = self.get((value, str(i)), at)
                    else:
                        raise VelaError(at, "对象展开需要数据", "E_TYPE")
                else:
                    if not isinstance(value, (list, str)):
                        raise VelaError(at, "数组展开需要数组或字符串", "E_TYPE")
                    self.capacity(len(out) + len(value), at, len(value))
                    out.extend(value)
            elif obj:
                self.capacity(len(out) + int(key not in out), at)
                out[key] = value
            else:
                self.capacity(len(out) + 1, at)
                out.append(value)
        return out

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
        if kind in ("id", "get"):
            return self.get(self.address(node, env), at)
        if kind in ("object", "array"):
            return self.collection(node, env)
        if kind == "choose":
            return self.eval(args[1] if truth(self.eval(args[0], env)) else args[2], env)
        if kind == "unary":
            value = self.eval(args[1], env)
            if args[0] == "!":
                return not truth(value)
            n = self.numeric(value, at)
            return -n if args[0] == "-" else n
        if kind == "binary":
            op, left, right = args
            x = self.eval(left, env)
            if op in ("&&", "||"):
                return self.eval(right, env) if truth(x) == (op == "&&") else x
            return self.binary(op, x, self.eval(right, env), at)
        if kind in ("assign", "update"):
            op, target, rhs = args
            ref = self.address(target, env)
            if kind == "update":
                old = self.numeric(self.get(ref, at), at)
                new = self.put(ref, old + (1 if op == "++" else -1), at)
                return new if rhs else old
            if op == "=":
                return self.put(ref, self.eval(rhs, env), at)
            return self.put(ref, self.binary(op[0], self.get(ref, at), self.eval(rhs, env), at), at)
        if kind == "lambda":
            self.charge(at, size=128)
            name = args[0]
            captured = Env(env) if name else env
            fn = Closure(*args, captured)
            if name:
                captured[name] = Cell(fn)
            return fn
        if kind == "call":
            callee, params = args
            receiver = None
            while callee.kind == "group":
                callee = callee.args[0]
            if callee.kind in ("id", "get"):
                ref = self.address(callee, env)
                receiver = ref[0]
                fn = self.get(ref, at, allow_macro=sink is not None)
            else:
                fn = self.eval(callee, env)
            arguments = [self.eval(n, env) for n in params]
            return self.call(fn, arguments, at, receiver, sink)
        raise VelaError(at, f"无法执行表达式 {kind}", "E_UNSUPPORTED")

    def native(self, name, args, receiver, at):
        v = args[0] if args else UNDEFINED
        if name == "Number":
            return self.numeric(v, at) if args else 0.0
        if name == "String":
            return self.string(self.text(v, at), at) if args else ""
        if name == "isFinite":
            return isinstance(v, float) and math.isfinite(v)
        if name in MATH:
            return math_call(name, [self.numeric(x, at) for x in args])
        if isinstance(receiver, float) and name in ("toFixed", "toString"):
            if name == "toString":
                if v is not UNDEFINED and self.numeric(v, at) != 10:
                    raise VelaError(at, "只支持十进制 toString()", "E_UNSUPPORTED")
                return self.string(decimal(receiver), at)
            n = self.numeric(v, at)
            n = 0 if math.isnan(n) else n
            if not -1 < n < 101:
                raise VelaError(at, "toFixed 位数应为 0 至 100", "E_TYPE")
            return self.string(fixed(receiver, int(n)), at)
        if not isinstance(receiver, list) or name not in ("push", "pop", "slice", "map", "join"):
            raise VelaError(at, f"调用 {name} 的对象类型错误", "E_TYPE")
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

            def bound(x, default):
                if x is UNDEFINED:
                    return default
                f = self.numeric(x, at)
                i = 0 if math.isnan(f) else int(max(-n, min(n, f)))
                return i if i >= 0 else n + i

            start = bound(v, 0)
            stop = bound(args[1], n) if len(args) > 1 else n
            size = max(0, stop - start)
            self.capacity(size, at, size)
            return receiver[start:stop]
        if not isinstance(v, (Closure, Native)):
            raise VelaError(at, "map 需要函数", "E_TYPE")
        self.capacity(n, at, n)
        result = []
        for i in range(n):
            if i >= len(receiver):
                raise VelaError(at, "map 结果不能产生空位", "E_UNSUPPORTED")
            result.append(self.call(v, [receiver[i], float(i), receiver], at))
        return result

    def call(self, fn, args, at, receiver=None, sink=None):
        self.charge(at, size=64)
        if not isinstance(fn, (Native, Closure)):
            raise VelaError(at, "调用目标不是函数", "E_TYPE")
        if len(self.stack) >= self.limits.depth:
            raise VelaError(at, "超出调用深度", "E_BUDGET")
        self.stack.append((fn.name or "<lambda>", at))
        try:
            if isinstance(fn, Native):
                return self.native(fn.name, args, receiver, at)
            local = Env(fn.env)
            self.charge(at, size=128 + 80 * len(fn.params))
            for i, name in enumerate(fn.params):
                local[name] = Cell(args[i] if i < len(args) else UNDEFINED, True)
            if fn.macro:
                if sink is None:
                    raise VelaError(at, "宏只能在视觉块中调用", "E_MACRO_CONTEXT")
                self.expand(fn, local, sink, at)
                return UNDEFINED
            if isinstance(fn.body, Expr):
                return self.eval(fn.body, local)
            try:
                self.execute(fn.body, local, None)
            except Jump as jump:
                if jump.kind != "return":
                    raise VelaError(at, "非法的跨函数跳转", "E_CONTROL_FLOW")
                return jump.value
            return UNDEFINED
        except VelaError as exc:
            if not exc.stack:
                exc.stack = tuple(self.stack)
            raise
        finally:
            self.stack.pop()

    def execute(self, block, parent, sink):
        env = Env(parent)
        self.charge(block.code[0].at if block.code else 0, size=96 + 96 * len(block.bindings))
        for name, decl in block.bindings.items():
            value = Closure(*decl.args, env) if decl.kind == "function" else UNSET
            env[name] = Cell(value, decl.kind == "let")
        for stmt in block.code:
            self.statement(stmt, env, sink)

    def statement(self, stmt, env, sink):
        kind, at, args = stmt.kind, stmt.at, stmt.args
        self.charge(at)
        if kind == "function":
            return
        if kind in ("let", "const"):
            name, init = args
            env[name].value = self.eval(init, env) if init else UNDEFINED
        elif kind == "macro":
            env[args[0]].value = Closure(*args, env, True, sink.lexical)
        elif kind == "expr":
            self.eval(args[0], env, sink)
        elif kind in ("break", "continue", "return"):
            raise Jump(kind, self.eval(args[0], env) if args else UNDEFINED)
        elif kind == "block":
            self.execute(args[0], env, sink)
        elif kind == "if":
            branch = args[1] if truth(self.eval(args[0], env)) else args[2]
            if branch:
                self.execute(branch, env, sink)
        elif kind == "loop":
            self.loop(stmt, env, sink)
        else:
            self.emit(stmt, env, sink)
            return
        if sink is not None and sink.visible:
            self.event("computed", kind, at)

    def loop(self, stmt, parent, sink):
        kind, init, cond, update, body = stmt.args
        at = stmt.at
        env = Env(parent)
        name = None
        if init:
            if init.kind != "expr":
                name = init.args[0]
                env[name] = Cell(UNSET, init.kind == "let")
            if kind != "of":
                self.statement(init, env, sink)
        if kind == "of":
            items = self.eval(cond, env)
            if not isinstance(items, (list, str)):
                raise VelaError(at, "for/of 需要数组或字符串", "E_TYPE")
            iterator = iter(items)
        while True:
            self.charge(at)
            if kind == "of":
                x = next(iterator, UNSET)
                if x is UNSET:
                    break
                env = Env(parent)
                env[name] = Cell(x, init.kind == "let")
            elif cond and not truth(self.eval(cond, env)):
                break
            batch = sink.batch() if sink is not None else None
            control = None
            try:
                self.execute(body, env, batch)
            except Jump as jump:
                control = jump
            if control and control.kind == "return":
                if batch:
                    self.commit(sink, batch, "iteration", at)
                raise control
            if not control or control.kind != "break":
                if name and kind == "for" and init.kind == "let":
                    previous = env[name].value
                    env = Env(parent)
                    env[name] = Cell(previous, True)
                if update:
                    self.eval(update, env)
            if batch:
                self.commit(sink, batch, "iteration", at)
            if control and control.kind == "break":
                break
