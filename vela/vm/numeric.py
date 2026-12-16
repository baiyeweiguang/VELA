"""Bounded specialization of numeric VELA closures.

Lower a closed set of expressions into registers. No host source is generated.
The VM executes the first call of each plan, including all binding, stack and
budget checks. Only fixed-cost paths can reuse that measurement.
"""

from functools import lru_cache
from itertools import groupby
from math import exp
from struct import pack

from ..common.rotation import sincos
from ..syntax.parser import Block
from .builtins import GLOBALS, Native
from .runtime import Closure
from .values import MATH, MATH_CONSTANTS, arithmetic, math_call


class Fallback(Exception):
    """Resume ordinary VM execution for exact semantics and diagnostics."""


DECLINE = (Fallback, ValueError, OverflowError, RecursionError)
VECTOR_BUILTINS = {"std:3d.dot", "std:3d.cross", "std:3d.normalize"}
VECTOR_OPS = {"load3", "dot", "cross", "normalize"}
FUSIBLE = VECTOR_OPS | {"+", "-", "*", "/", "neg"}
BINARY = {"+", "-", "*", "/", "%", "**", "&", "|", "^", "<<", ">>", ">>>"}


def _item(values, key, expected=float):
    if type(values) is not list or not key.is_integer() or not 0 <= key < len(values):
        raise Fallback
    value = values[int(key)]
    if type(value) is not expected:
        raise Fallback
    return value


class Plan:
    def __init__(self, vm, fn, args, *, batch=False):
        arity = len(args)
        if arity > 32:
            raise Fallback
        self.arity = arity
        self.batch = batch
        self.extensions = vm.numeric_extensions
        self.started = False
        self.rows = []
        self.values = [0.0] * arity
        self.code = []
        self.active = set()
        self.fixed = set()
        self.common = {}
        self.numbers = set()
        self.cells = {}
        self.live = {}
        self.writes = {}
        self.vector_calls = 0
        self.tables = False
        self.remaining = 512  # Includes helper expansion and unrolled loop bodies.
        result = self.function(fn, range(arity))
        self.vector = isinstance(result, tuple)
        self.outputs = result if self.vector else (result,)
        # Only constant operands can fold. Never reassociate floating-point
        # expressions or commute arguments (not even the two signed zeroes).
        self.ops = []
        if self.vector_calls:
            self.vector_blocks(vm)
        else:
            for dst, op, src in self.code:
                evaluate = _operation(op, src, vm)
                if self.fixed.issuperset(src):
                    self.values[dst] = evaluate(self.values)
                    self.fixed.add(dst)
                else:
                    self.ops.append((dst, evaluate))
        self.common.clear()
        # Validate the metered call too. A string or iterator could otherwise
        # change the cost or cause destructive destructuring in the VM.
        _evaluate(self, args)

    def vector_blocks(self, vm):
        # Keep unsupported operations (e.g. reproducible trig) in their exact
        # position. A block only exports registers read beyond its boundary.
        block = getattr(vm.backend3d.stdlib, "VectorBlock", None)
        if block is None:
            raise Fallback
        groups = [list(g) for _, g in groupby(self.code, key=lambda row: row[1] in FUSIBLE)]
        live = set(self.outputs)
        live.update(src for _, src in self.writes.values())
        for group in reversed(groups):
            if any(op in VECTOR_OPS for _, op, _ in group):
                self.ops.append((None, block(len(self.values), group, sorted(live))))
            else:
                for dst, op, src in reversed(group):
                    self.ops.append((dst, _operation(op, src, vm)))
            for _, _, src in group:
                live.update(src)
        self.ops.reverse()

    def account_vectors(self, vm, count=1):
        # The first, metered call already accounted for its own builtins.
        if self.vector_calls:
            calls = self.vector_calls * count
            vm.backend3d.counters["model_calls"] += calls
            vm.numeric_stats["vector_calls"] += calls

    def spend(self, size=1):
        self.remaining -= size
        if self.remaining < 0:
            raise Fallback

    def slot(self, value):
        self.values.append(value)
        return len(self.values) - 1

    def constant(self, value):
        if type(value) is not float:
            raise Fallback
        key = pack("d", value)
        if key not in self.common:
            slot = self.common[key] = self.slot(value)
            self.fixed.add(slot)
        return self.common[key]

    def emit(self, op, *operands):
        key = op, operands
        if key not in self.common:
            dst = self.slot(0.0)
            if op in ("load3", "cross", "normalize"):
                self.common[key] = (dst, self.slot(0.0), self.slot(0.0))
            else:
                self.common[key] = dst
            self.code.append((dst, op, operands))
            if op == "row":
                self.rows.append(dst)
        return self.common[key]

    def capture(self, node, env, local):
        if node.kind == "id" and node.args[0] not in local:
            cell = env.resolve(node.args[0], node.at)
            # Calls from unrelated expressions may interleave arbitrary writes.
            if cell.writable and not self.batch:
                raise Fallback
            return cell.value
        if node.kind == "get":
            obj, key = node.args
            if (obj.kind == "id" and key.kind == "str"
                    and self.capture(obj, env, local) is GLOBALS["Math"]):
                if key.args[0] in MATH:
                    return Native(key.args[0])
                if key.args[0] in MATH_CONSTANTS:
                    return MATH_CONSTANTS[key.args[0]]
        raise Fallback

    def cell(self, cell):
        # All helpers share a single register per lexical cell, even if their
        # environments shadow each other's names. Writable values cannot fold.
        if type(cell.value) is not float:
            raise Fallback
        if id(cell) not in self.cells:
            slot = self.cells[id(cell)] = self.slot(cell.value)
            self.live[slot] = cell
        return self.cells[id(cell)]

    def read(self, node, env, local):
        name = node.args[0]
        if name in local:
            slot = local[name]
            if slot is None:  # Temporal dead zone.
                raise Fallback
            if not isinstance(slot, tuple) and slot < self.arity:
                self.numbers.add(slot)
            return slot
        cell = env.resolve(name, node.at)
        if cell.writable:
            slot = self.cell(cell)
            return self.writes[slot][1] if slot in self.writes else slot
        return self.constant(cell.value)

    def lookup(self, obj, key, env, local, *, row=False):
        op = "row" if row else "item"
        if obj.kind == "get" and not row:
            table = self.lookup(*obj.args, env, local, row=True)
            return self.emit(op, table, self.scalar(key, env, local))
        if obj.kind != "id" or obj.args[0] in local:
            table = local[obj.args[0]] if obj.kind == "id" else self.value(obj, env, local)
            if isinstance(table, tuple) and not row:
                if key.kind == "str" and key.args[0] == "length":
                    return self.constant(float(len(table)))
                index = self.scalar(key, env, local)
                if index not in self.fixed:
                    raise Fallback
                i = self.values[index]
                if not i.is_integer() or not 0 <= i < len(table):
                    raise Fallback
                return table[int(i)]
            if not isinstance(table, int) or table >= self.arity or key.kind == "str":
                raise Fallback
            return self.emit(op, table, self.scalar(key, env, local))
        data = self.capture(obj, env, local)
        if type(data) is not list:
            raise Fallback
        if key.kind == "str" and key.args[0] == "length" and self.batch and not row:
            return self.constant(float(len(data)))
        index = self.scalar(key, env, local)
        # A const array is still mutable. Only a closed batch allows folding
        # reads. Other plans recheck the current element on every invocation.
        if self.batch and not row and index in self.fixed:
            return self.constant(_item(data, self.values[index]))
        self.tables = True
        return self.emit(op, self.slot(data), index)

    def point(self, node, env, local):
        # Arrays from the caller can change size or contents between calls.
        # Keep their identity and validate all three components every time.
        if node.kind == "id":
            name = node.args[0]
            if name not in local:
                data = self.capture(node, env, local)
                if type(data) is not list:
                    raise Fallback
                self.tables = True
                return self.emit("load3", self.slot(data))
            slot = local[name]
            if isinstance(slot, int) and slot < self.arity:
                return self.emit("load3", slot)
        if node.kind == "get" and node.args[0].kind == "id":
            slot = self.lookup(*node.args, env, local, row=True)
            return self.emit("load3", slot)
        value = self.value(node, env, local)
        if not isinstance(value, tuple) or len(value) != 3:
            raise Fallback
        return value

    def scalar(self, node, env, local):
        value = self.value(node, env, local)
        if isinstance(value, tuple):
            raise Fallback
        return value

    def value(self, node, env, local):
        self.spend()
        kind, args = node.kind, node.args
        if kind == "id":
            return self.read(node, env, local)
        if kind == "const":
            return self.constant(args[0])
        if kind == "get":
            if args[1].kind == "str" and args[1].args[0] in MATH_CONSTANTS:
                return self.constant(self.capture(node, env, local))
            return self.lookup(*args, env, local)
        if kind == "group":
            return self.value(args[0], env, local)
        if kind == "array":
            items = args[0]
            self.spend(len(items))
            if not items or any(k != "item" for k, _, _ in items):
                raise Fallback
            return tuple(self.scalar(x, env, local) for _, _, x in items)
        if kind == "unary" and args[0] in ("+", "-"):
            x = self.scalar(args[1], env, local)
            return x if args[0] == "+" else self.emit("neg", x)
        if kind == "binary" and args[0] in BINARY:
            return self.emit(args[0], *(self.scalar(x, env, local) for x in args[1:]))
        if kind == "call":
            fn = self.capture(args[0], env, local)
            if isinstance(fn, Closure):
                # A forwarded parameter may be a vector. Let the callee
                # establish its guards, except for defaulted parameters.
                inputs = tuple(
                    local[x.args[0]] if x.kind == "id" and local.get(x.args[0]) is not None
                    else self.value(x, env, local) for x in args[1]
                )
                return self.function(fn, inputs)
            if isinstance(fn, Native) and fn.name in VECTOR_BUILTINS:
                op = fn.name.removeprefix("std:3d.")
                if len(args[1]) != (1 if op == "normalize" else 2):
                    raise Fallback
                self.vector_calls += 1
                inputs = [i for x in args[1] for i in self.point(x, env, local)]
                return self.emit(op, *inputs)
            inputs = tuple(self.scalar(x, env, local) for x in args[1])
            if isinstance(fn, Native) and (
                fn.name in MATH or (fn.name, len(inputs)) in self.extensions
            ):
                return self.emit(fn.name, *inputs)
        raise Fallback

    def assign(self, expr, env, local, mutable):
        if expr.kind != "assign":
            raise Fallback
        op, target, rhs = expr.args
        if target.kind != "id" or op != "=" and op[:-1] not in BINARY:
            raise Fallback
        name = target.args[0]
        if name in local:
            if name not in mutable or local[name] is None:
                raise Fallback
        else:
            cell = env.resolve(name, target.at)
            if not cell.writable or len(self.active) != 1:
                raise Fallback
            slot = self.cell(cell)
        old = self.read(target, env, local) if op != "=" else None
        value = self.scalar(rhs, env, local)
        if isinstance(old, tuple):
            raise Fallback
        if old is not None:
            value = self.emit(op[:-1], old, value)
        if name in local:
            local[name] = value
        else:
            self.writes[slot] = cell, value

    def loop(self, stmt, env, local, mutable):
        kind, init, test, update, body = stmt.args
        if (kind != "for" or not init or init.kind != "let" or len(init.args) != 1
                or not test or test.kind != "binary" or not update or len(update) != 1):
            raise Fallback
        var, start = init.args[0]
        op, lhs, stop = test.args
        step = update[0]
        if (var.kind != "id" or not start or start.kind != "const" or op != "<"
                or lhs.kind != "id" or lhs.args != var.args
                or step.kind != "update" or step.args[0] != "++"
                or step.args[1].kind != "id" or step.args[1].args != var.args):
            raise Fallback
        name = var.args[0]
        if (name in local or name in body.bindings
                or stop.kind not in ("const", "id", "get")
                or stop.kind == "get" and stop.args[1].kind != "str"):
            raise Fallback
        if stop.kind == "id":
            bound = stop.args[0]
            if bound in mutable or bound not in local and env.resolve(bound, stop.at).writable:
                raise Fallback
        local[name] = None
        end = self.scalar(stop, env, local)
        lo, hi = start.args[0], self.values[end]
        if (end not in self.fixed or type(lo) is not float or not lo.is_integer()
                or not hi.is_integer() or not 0 <= lo <= hi <= 2**53 or hi - lo > 64):
            raise Fallback
        for i in range(int(lo), int(hi)):
            self.spend()
            local[name] = self.constant(float(i))
            child = local.copy()
            self.statements(body, body.code, env, child, mutable.copy())
            for key in local:
                if key not in body.bindings:
                    local[key] = child[key]
        del local[name]

    def bind(self, pattern, value, local):
        if pattern.kind == "id":
            local[pattern.args[0]] = value
            return
        if pattern.kind != "p_array" or not pattern.args[0]:
            raise Fallback
        items = pattern.args[0]
        self.spend(len(items))
        for i, item in enumerate(items):
            if item is None or item.kind != "id":
                raise Fallback
            if isinstance(value, tuple) and i < len(value):
                slot = value[i]
            elif isinstance(value, int) and value < self.arity:
                slot = self.emit("item", value, self.constant(float(i)))
            else:
                raise Fallback
            local[item.args[0]] = slot

    def statements(self, body, code, env, local, mutable):
        self.spend(len(code) + len(body.bindings))
        local.update(dict.fromkeys(body.bindings))
        mutable.difference_update(body.bindings)
        for stmt in code:
            if stmt.kind in ("const", "let"):
                for pattern, value in stmt.args:
                    if value is None or (stmt.kind == "let" and pattern.kind != "id"):
                        raise Fallback
                    self.bind(pattern, self.value(value, env, local), local)
                    if stmt.kind == "let":
                        mutable.add(pattern.args[0])
            elif stmt.kind == "expr":
                self.assign(stmt.args[0], env, local, mutable)
            elif stmt.kind == "loop":
                self.loop(stmt, env, local, mutable)
            else:
                raise Fallback

    def function(self, fn, inputs):
        if fn.macro or fn in self.active:
            raise Fallback
        self.spend(len(fn.params))
        self.active.add(fn)
        local = {}
        for i, param in enumerate(fn.params):
            if param.kind == "default":
                param, default = param.args
                if param.kind != "id" or default.kind != "const":
                    raise Fallback
                if i >= len(inputs):
                    local[param.args[0]] = self.constant(default.args[0])
                    continue
                if isinstance(inputs[i], int) and inputs[i] < self.arity:
                    self.numbers.add(inputs[i])  # undefined would execute the default
            if i >= len(inputs):
                raise Fallback
            self.bind(param, inputs[i], local)
        body = fn.body
        if isinstance(body, Block):
            if not body.code or len(body.code) > self.remaining:
                raise Fallback
            result = body.code[-1]
            if result.kind != "return" or not result.args:
                raise Fallback
            self.statements(body, body.code[:-1], fn.env, local, set(local))
            body = result.args[0]
        outputs = self.value(body, fn.env, local)
        self.active.remove(fn)
        return outputs


def _operation(op, args, vm):
    # Use VELA arithmetic (including division by zero) and reproducible trig.
    if op == "*":
        return lambda r: r[args[0]] * r[args[1]]
    if op == "+":
        return lambda r: r[args[0]] + r[args[1]]
    if op == "-":
        return lambda r: r[args[0]] - r[args[1]]
    if op == "neg":
        return lambda r: -r[args[0]]
    if op == "row":
        return lambda r: _item(r[args[0]], r[args[1]], list)
    if op == "item":
        return lambda r: _item(r[args[0]], r[args[1]])
    if op in BINARY:
        return lambda r: arithmetic(op, r[args[0]], r[args[1]])
    if op in ("sin", "cos") and len(args) == 1:
        cache = vm.numeric_cache
        if "trig" not in cache:
            cache["trig"] = vm.native_sincos or lru_cache(maxsize=32768)(sincos)
        lookup = cache["trig"]
        channel = int(op == "cos")

        def trig(r):
            angle = r[args[0]]
            # Python cache keys compare both signed zeroes equal.
            return (lookup(angle) if angle else sincos(angle))[channel]

        return trig
    if op in ("min", "max") and len(args) == 2:
        a, b = args
        minimum = op == "min"

        def select(r):
            x, y = r[a], r[b]
            if x < y:
                return x if minimum else y
            if y < x:
                return y if minimum else x
            # Signed zero and NaN require the language's tie-breaking rule.
            return math_call(op, [x, y])

        return select
    if op == "abs" and len(args) == 1:
        return lambda r: abs(r[args[0]])
    if op == "exp" and len(args) == 1:
        return lambda r: exp(r[args[0]])
    extension = vm.numeric_extensions.get((op, len(args)))
    if extension is not None:
        return lambda r: extension(*(r[i] for i in args))
    return lambda r: math_call(op, [r[i] for i in args])


def _evaluate(plan, args):
    if len(args) != plan.arity or any(type(args[i]) is not float for i in plan.numbers):
        raise Fallback
    r = plan.values
    r[:plan.arity] = args
    for slot, cell in plan.live.items():
        if type(cell.value) is not float:
            raise Fallback
        r[slot] = cell.value
    for dst, evaluate in plan.ops:
        if dst is None:
            evaluate(r)
        else:
            r[dst] = evaluate(r)
    return [r[i] for i in plan.outputs] if plan.vector else r[plan.outputs[0]]


def _probe(vm, fn, args, at, plan):
    steps, size = vm.steps, vm.allocated
    result = vm.call(fn, args, at)
    plan.steps = vm.steps - steps
    plan.size = vm.allocated - size
    plan.depth = len(vm.stack)
    return result


def _run(vm, args, at, plan):
    if (len(vm.stack) > plan.depth or vm.steps + plan.steps > vm.limits.steps
            or vm.allocated + plan.size > vm.limits.allocation):
        raise Fallback
    result = _evaluate(plan, args)
    vm.charge(at, plan.steps, plan.size)
    plan.account_vectors(vm)
    for cell, output in plan.writes.values():
        cell.value = plan.values[output]
    if not plan.started:
        vm.numeric_stats["batches"] += 1
        plan.started = True
    vm.numeric_stats["calls"] += 1
    return result


def bind_numeric(vm, fn, at):
    """A batch has no intervening user code. Retire on the first failed guard."""
    pending = isinstance(fn, Closure)
    plan = None

    def call(args):
        nonlocal plan, pending
        if pending:
            pending = False
            try:
                plan = Plan(vm, fn, args, batch=True)
            except DECLINE:
                pass
            else:
                return _probe(vm, fn, args, at, plan)
        elif plan is not None:
            try:
                return _run(vm, args, at, plan)
            except DECLINE:
                plan = None
        return vm.call(fn, args, at)

    return call


def try_call(vm, fn, args, at):
    """Specialize frequently invoked closures independently of their call sites."""
    state = fn._numeric
    if state is None:
        return None
    if fn.macro:
        fn._numeric = None
        return None
    if type(state) is int:
        if state < 4:
            fn._numeric = state + 1
            return None
        fn._numeric = None
        # Bound retained programs even if the source keeps creating closures.
        slots = vm.numeric_cache.get("slots", 0)
        if slots >= 32768:
            return None
        try:
            state = Plan(vm, fn, args)
        except DECLINE:
            return None
        vm.numeric_cache["slots"] = slots + len(state.values)
        result = _probe(vm, fn, args, at, state)
        fn._numeric = state
    elif len(vm.stack) > state.depth:
        # A deeper caller needs the VM's full stack checks. A successful
        # same-signature call also proves the old plan fits at this depth.
        try:
            _evaluate(state, args)
        except DECLINE:
            fn._numeric = None
            return None
        result = _probe(vm, fn, args, at, state)
    else:
        try:
            result = _run(vm, args, at, state)
        except DECLINE:
            fn._numeric = None
            return None
    # A retained plan must not keep its caller's arguments alive.
    state.values[:state.arity] = [0.0] * state.arity
    for slot in state.rows:
        state.values[slot] = None
    return result
