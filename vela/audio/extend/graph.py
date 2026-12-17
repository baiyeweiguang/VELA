"""Lower a waveform to a sample-ordered DAG and execute it once per event."""

from __future__ import annotations

import math
from array import array
from collections.abc import Callable
from dataclasses import dataclass
from weakref import ref

from ...common.errors import VelaError
from ...vm.runtime import Closure
from .. import backend
from ..core.sampling import append_sample
from .api import PARAMS, SIGNATURES, Wave, finite, valid
from .dsp import make_kernel


def _storage(op, args, data, rate):
    size = 512 + len(args) * 16
    if isinstance(data, tuple):
        # Packed PCM is borrowed directly by both renderers.
        size += len(data) * 16
    if op == "delay":
        size += max(1, int(rate * args[1] + .5)) * 16
    if op == "reverb":
        size += sum(int(rate * t + .5) for t in (.0297, .0371, .0411, .0437)) * 16
    return size


def _lower(vm, wave, rate, at):
    """Postorder, left to right. Only library nodes fan out. An arbitrary
    callback used twice as an argument must still be called twice.
    Integers reference earlier slots and floats are constant parameters.
    """
    nodes, slots = [], {}
    stack = [(wave, [])]
    cost = 0
    while stack:
        w, refs = stack[-1]
        if len(refs) < len(w.args):
            x = w.args[len(refs)]
            if isinstance(x, float):
                refs.append(x)
            elif isinstance(x, Wave):
                if x in slots:
                    refs.append(slots[x])
                else:
                    stack.append((x, []))
            else:
                refs.append(len(nodes))
                nodes.append(("call", (), x))
                vm.charge(at, 1, 128)
            continue
        stack.pop()
        slots[w] = len(nodes)
        nodes.append((w.op, tuple(refs), w.data))
        cost += 1 + len(refs)
        vm.charge(at, 1 + len(refs), _storage(w.op, refs, w.data, rate))
    return nodes, cost


def _callback(vm, target):
    stereo = None
    numeric = vm.numeric_call if isinstance(target, Closure) else None
    # The wave owns its callbacks. Keeping a closure here would let a cached
    # reader reach its own weak key through the closure's environment.
    callback = ref(target)

    def call(s, n, at):
        nonlocal stereo
        fn = callback()
        args = [s, float(n)]
        # Other inputs can mutate captured cells between samples. Use the
        # guarded per-call optimizer here, never a closed batch plan.
        x = numeric(vm, fn, args, at) if numeric else None
        if x is None:
            x = vm.call(fn, args, at)
        pair = isinstance(x, list)
        if (stereo is not None and stereo != pair) or (pair and len(x) != 2):
            raise VelaError(at, "The input waveform must consistently return numbers or [L,R] pairs", "E_AUDIO_SAMPLE")
        stereo = pair
        return tuple(x) if pair else x

    return call


def _bind(vm, nodes, rate):
    """Build the interruptible reference loop, also used for mixed VELA graphs."""
    steps = []
    for op, args, data in nodes:
        if op == "call":
            kernel = _callback(vm, data)
            checks = ()
        else:
            kernel = make_kernel(op, args, data, rate)
            kinds = SIGNATURES[op][0].split()
            checks = [(i, k) for i, (arg, k) in enumerate(zip(args, kinds))
                      if isinstance(arg, int) and (k == "mono" or k in PARAMS)]
        steps.append((op, kernel, list(args), checks,
                      [(i, a) for i, a in enumerate(args) if isinstance(a, int)]))

    def tick(s, n, at, slots):
        for index, (op, kernel, values, checks, refs) in enumerate(steps):
            for i, slot in refs:
                values[i] = slots[slot]
            for i, kind in checks:
                x = values[i]
                if not (finite(x) if kind == "mono" else valid(kind, x, rate)):
                    raise VelaError(at, f"Invalid {kind} input to {op}. Expected a valid mono sample", "E_AUDIO_SAMPLE")
            try:
                x = kernel(s, n, at) if op == "call" else kernel(s, n, values)
            except VelaError:
                raise
            except (ValueError, ArithmeticError) as exc:
                raise VelaError(at, f"{op} sample computation is out of range", "E_AUDIO_SAMPLE") from exc
            if not (all(map(finite, x)) if isinstance(x, tuple) else finite(x)):
                raise VelaError(at, f"{op} requires finite samples", "E_AUDIO_SAMPLE")
            slots[index] = x
        return slots[-1]

    return tick


def _expressions(vm, nodes):
    """Use the existing numeric VM proof. No writes or indirect table
    accesses are allowed across callbacks. Bound speculative plan storage.
    """
    from ..core.kernel import prepare

    if not vm.numeric_enabled or vm.on_step:
        return None
    result = []
    slots = 0
    for node in nodes:
        if node[0] == "call":
            plan = prepare(vm, node[2])
            # The DSP expression kernel only accepts scalar instructions.
            # Leave 3D blocks to the numeric VM so it also meters model calls.
            if plan is None or plan.tables or plan.writes or plan.vector_calls:
                return None
            slots += len(plan.values)
            if slots > 32768:
                return None
            node = ("expr", (), (plan.values, plan.code, plan.outputs))
        result.append(node)
    return result


def _native(vm, nodes, frames, rate):
    if not getattr(backend.module, "packed_pcm", False) and any(
            isinstance(data, memoryview) for _, _, data in nodes):
        return None
    result = backend.module.render(nodes, frames, rate)
    if result is not None:
        vm.audio_stats["optimized_events"] += 1
        channels, pcm = result
        return channels, array("f", pcm)


def render(vm, wave, frames, rate, at):
    nodes, cost = _lower(vm, wave, rate, at)
    vm.charge(at, cost * frames)
    expressions = None
    if backend.module is not None and vm.cancel is None:
        if all(op != "call" for op, _, _ in nodes):
            # A declined plan has no external effects. Replay in Python to
            # attach the first invalid value to its exact frame.
            result = _native(vm, nodes, frames, rate)
            if result is not None:
                return result
        elif frames > 1:
            expressions = _expressions(vm, nodes)

    tick = _bind(vm, nodes, rate)
    slots = [None] * len(nodes)
    pcm = array("f")
    before = vm.steps, vm.allocated
    for n in range(frames):
        try:
            if vm.cancel is not None and not n % 256:
                vm.charge(at, 0)
            x = tick(n / rate, n, at, slots)
            if isinstance(x, tuple):
                append_sample(pcm, x[0], at, 0)
                append_sample(pcm, x[1], at, 1)
            else:
                append_sample(pcm, x, at, 0)
        except VelaError as exc:
            exc.details.update(sample_index=n, sample_time=n / rate)
            raise
        if n == 0 and expressions is not None:
            # Meter the first VM sample exactly once, as in core.kernel.
            # A late decline resumes with this live reader at frame one.
            steps = (vm.steps - before[0]) * (frames - 1)
            size = (vm.allocated - before[1]) * (frames - 1)
            if vm.steps + steps <= vm.limits.steps and vm.allocated + size <= vm.limits.allocation:
                result = _native(vm, expressions, frames, rate)
                if result is not None:
                    vm.charge(at, steps, size)
                    return result
    return len(pcm) // frames, pcm


@dataclass(slots=True)
class _Reader:
    tick: Callable
    cost: int
    slots: list
    next_n: int = 0
    active: bool = False


def read(vm, wave, args, at):
    """Direct wave(s[,n]) expressions. Stateful DSP needs contiguous samples."""
    if not 1 <= len(args) <= 2 or not finite(args[0]):
        raise VelaError(at, "A waveform expects a finite time in seconds and an optional sample index", "E_TYPE")
    s, rate = args[0], vm.audio_options.sample_rate
    if len(args) == 2:
        if not valid("seed", args[1], rate):
            raise VelaError(at, "Sample index must be a nonnegative safe integer", "E_TYPE")
        n = int(args[1])
    else:
        n = math.floor(s * rate + .5) if abs(s) < 2**53 / rate else 2**53
    reader = vm.audio_readers.get(wave)
    if wave.sequential:
        if (not 0 <= n < 2**53 or s != n / rate
                or n and (reader is None or reader.active or n != reader.next_n)):
            raise VelaError(at, "Read stateful waveforms sequentially from time 0 at the sample rate", "E_TYPE")
    if reader is None or (wave.sequential and not n):
        nodes, cost = _lower(vm, wave, rate, at)
        fresh = _Reader(_bind(vm, nodes, rate), cost, [None] * len(nodes))
        # Restarting at zero inside a callback must not reset the outer DSP.
        if reader is None or not reader.active:
            vm.audio_readers[wave] = fresh
        reader = fresh
    if reader.active:
        # Stateless kernels can be reused, but the outer call still needs
        # the node outputs it computed before entering this callback.
        vm.charge(at, reader.cost, 64 + 8 * len(reader.slots))
        value = reader.tick(s, n, at, [None] * len(reader.slots))
    else:
        vm.charge(at, reader.cost)
        reader.active = True
        try:
            value = reader.tick(s, n, at, reader.slots)
            reader.next_n = n + 1
        finally:
            reader.active = False
    if isinstance(value, tuple):
        vm.capacity(2, at, 2)
        return list(value)
    return value
