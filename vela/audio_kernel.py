"""Lower pure, straight-line waveforms to a small numeric register program.

Only the operations below can enter a program. User names never become host
code. Re-read captures for each event, including those of inlined helpers.
"""

from array import array
from functools import lru_cache
from math import isfinite

from .model import VelaError
from .parser import Block
from .rotation import sincos
from .runtime import Closure
from .stdlib import GLOBALS, Native
from .values import MATH, MATH_CONSTANTS, arithmetic, math_call


class _Fallback(Exception):
    """Use ordinary VM calls, including for their precise source diagnostics."""


class _Plan:
    def __init__(self):
        self.values = [0.0, 0.0]  # Local seconds, then sample index.
        self.code = []
        self.active = set()
        self.remaining = 256  # Bound AST traversal including all helper inlining.

    def emit(self, op, *operands):
        dst = len(self.values)
        self.values.append(0.0)
        self.code.append((dst, op, operands))
        return dst

    @staticmethod
    def capture(node, env, local):
        if node.kind == "id" and node.args[0] not in local:
            return env.resolve(node.args[0], node.at).value
        if node.kind == "get":
            obj, key = node.args
            if (
                obj.kind == "id" and obj.args[0] not in local and key.kind == "str"
                and env.resolve(obj.args[0], obj.at).value is GLOBALS["Math"]
            ):
                if key.args[0] in MATH:
                    return Native(key.args[0])
                if key.args[0] in MATH_CONSTANTS:
                    return MATH_CONSTANTS[key.args[0]]
        raise _Fallback

    def scalar(self, node, env, local):
        self.remaining -= 1
        if self.remaining < 0:
            raise _Fallback
        kind, args = node.kind, node.args
        if kind == "id" and args[0] in local:
            slot = local[args[0]]
            if slot is None:  # Block binding in its temporal dead zone.
                raise _Fallback
            return slot
        if kind in ("const", "id", "get"):
            number = args[0] if kind == "const" else self.capture(node, env, local)
            if type(number) is not float:
                raise _Fallback
            self.values.append(number)
            return len(self.values) - 1
        if kind == "group":
            return self.scalar(args[0], env, local)
        if kind == "unary" and args[0] in ("+", "-"):
            x = self.scalar(args[1], env, local)
            return x if args[0] == "+" else self.emit("neg", x)
        if kind == "binary" and args[0] in ("+", "-", "*", "/", "%", "**"):
            return self.emit(args[0], *(self.scalar(x, env, local) for x in args[1:]))
        if kind == "call":
            fn = self.capture(args[0], env, local)
            inputs = tuple(self.scalar(x, env, local) for x in args[1])
            if isinstance(fn, Closure):
                return self.function(fn, inputs)[0]
            if isinstance(fn, Native) and (
                fn.name in MATH or fn.name == "noise" and len(inputs) in (1, 2)
            ):
                return self.emit(fn.name, *inputs)
        raise _Fallback

    def function(self, fn, inputs, *, stereo=False):
        if fn.macro or fn in self.active or len(fn.params) > len(inputs):
            raise _Fallback
        self.active.add(fn)
        local = {}
        for param, slot in zip(fn.params, inputs):
            if param.kind != "id":
                raise _Fallback
            local[param.args[0]] = slot
        body = fn.body
        if isinstance(body, Block):
            if not body.code or max(len(body.code) - 1, len(body.bindings)) > self.remaining:
                raise _Fallback
            local.update(dict.fromkeys(body.bindings))
            result = body.code[-1]
            if result.kind != "return" or not result.args:
                raise _Fallback
            for stmt in body.code[:-1]:
                if stmt.kind not in ("const", "let"):
                    raise _Fallback
                for pattern, value in stmt.args:
                    if pattern.kind != "id" or value is None:
                        raise _Fallback
                    local[pattern.args[0]] = self.scalar(value, fn.env, local)
            body = result.args[0]
        if stereo and body.kind == "array":
            items = body.args[0]
            if len(items) != 2 or any(kind != "item" for kind, _, _ in items):
                raise _Fallback
            outputs = tuple(self.scalar(x, fn.env, local) for _, _, x in items)
        else:
            outputs = (self.scalar(body, fn.env, local),)
        self.active.remove(fn)
        return outputs


def _operation(op, args, cache):
    # Use VELA arithmetic (including division by zero) and reproducible trig.
    if op == "*":
        return lambda r: r[args[0]] * r[args[1]]
    if op == "+":
        return lambda r: r[args[0]] + r[args[1]]
    if op == "-":
        return lambda r: r[args[0]] - r[args[1]]
    if op == "neg":
        return lambda r: -r[args[0]]
    if op in ("/", "%", "**"):
        return lambda r: arithmetic(op, r[args[0]], r[args[1]])
    if op in ("sin", "cos") and len(args) == 1:
        # Different gains or noise seeds can share a periodic carrier, even
        # when the final event buffers differ. Keep only a bounded window.
        if "trig" not in cache:
            cache["trig"] = lru_cache(maxsize=32768)(sincos)
        lookup = cache["trig"]
        channel = int(op == "cos")

        def trig(r):
            angle = r[args[0]]
            # Python cache keys compare both signed zeroes equal.
            return (lookup(angle) if angle else sincos(angle))[channel]

        return trig
    if op == "noise":
        from .audio import noise

        return lambda r: noise(*(r[i] for i in args))
    return lambda r: math_call(op, [r[i] for i in args])


def _render(plan, outputs, frames, rate, cache, first):
    ops = [(dst, _operation(op, args, cache)) for dst, op, args in plan.code]
    r = plan.values
    pcm = array("f", first if len(outputs) == 2 else [first])
    if not all(map(isfinite, pcm)):
        raise _Fallback
    for n in range(1, frames):
        r[0], r[1] = n / rate, float(n)
        for dst, evaluate in ops:
            r[dst] = evaluate(r)
        for index in outputs:
            pcm.append(r[index])
            if not isfinite(pcm[-1]):
                raise _Fallback
    return pcm


def try_sample(vm, fn, frames, sample_rate, at):
    """Return (channels, PCM) or decline without committing any VM charges."""
    if not isinstance(fn, Closure) or vm.cancel is not None:
        return None
    steps, allocated = vm.steps, vm.allocated
    try:
        plan = _Plan()
        outputs = plan.function(fn, (0, 1), stereo=True)
        # No branches, writes, dynamic dispatch or coercions. Every call has
        # the same cost. Probe the active VM once to check stack, string and
        # array limits, and to meter exactly, even for a cache hit.
        first = vm.call(fn, [0.0, 0.0], at)
        cost = (vm.steps - steps) * (frames - 1)
        size = (vm.allocated - allocated) * (frames - 1)
        if vm.steps + cost > vm.limits.steps or vm.allocated + size > vm.limits.allocation:
            raise _Fallback
        # Byte keys distinguish +0 and -0. Do not retain closures or VM scopes.
        key = frames, sample_rate, outputs, tuple(plan.code), array("d", plan.values).tobytes()
        pcm = vm.audio_cache.get(key)
        if pcm is None:
            pcm = _render(plan, outputs, frames, sample_rate, vm.audio_cache, first)
            if len(vm.audio_cache) < 256:
                vm.audio_cache[key] = pcm
        else:
            vm.audio_stats["cache_hits"] += 1
    except (_Fallback, VelaError, ValueError, OverflowError, RecursionError):
        vm.steps, vm.allocated = steps, allocated
        return None
    vm.charge(at, cost, size)
    vm.audio_stats["optimized_events"] += 1
    return len(outputs), pcm
