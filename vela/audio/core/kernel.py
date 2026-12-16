"""Render the tail of a fixed-cost waveform after its first VM sample."""

from array import array
from math import isfinite

from ...vm.numeric import DECLINE, Fallback, Plan
from ...vm.runtime import Closure


def _render(plan, frames, rate, first):
    r = plan.values
    pcm = first[:]  # Keep the VM's validated prefix intact on a late fallback.
    for n in range(1, frames):
        r[0], r[1] = n / rate, float(n)
        for dst, evaluate in plan.ops:
            if dst is None:
                evaluate(r)
            else:
                r[dst] = evaluate(r)
        for index in plan.outputs:
            pcm.append(r[index])
            if not isfinite(pcm[-1]):
                raise Fallback
        if plan.writes:
            # A recurrence may swap values. Read all sources before copying.
            updated = [r[src] for _, src in plan.writes.values()]
            for slot, value in zip(plan.writes, updated):
                r[slot] = value
    return pcm


def prepare(vm, fn):
    """Capture the initial state before the first sample changes any cells."""
    if not isinstance(fn, Closure) or vm.cancel is not None:
        return None
    try:
        plan = Plan(vm, fn, [0.0, 0.0], batch=True)
    except DECLINE:
        return None
    return plan if not plan.vector or len(plan.outputs) == 2 else None


def try_sample(vm, plan, frames, sample_rate, at, first, before):
    """Return full PCM or leave the VM at the end of the first sample."""
    steps, allocated = before
    try:
        for slot, (cell, _) in plan.writes.items():
            plan.values[slot] = cell.value
        cost = (vm.steps - steps) * (frames - 1)
        size = (vm.allocated - allocated) * (frames - 1)
        if vm.steps + cost > vm.limits.steps or vm.allocated + size > vm.limits.allocation:
            raise Fallback
        # Do not cache mutable tables or a state transition. Byte keys
        # distinguish +0 and -0 without retaining closures or VM scopes.
        key = None
        if not plan.tables and not plan.writes:
            key = (frames, sample_rate, plan.outputs, tuple(plan.code),
                   array("d", plan.values).tobytes())
        pcm = vm.audio_cache.get(key)
        if pcm is None:
            pcm = _render(plan, frames, sample_rate, first)
            if key is not None and len(vm.audio_cache) < 256:
                vm.audio_cache[key] = pcm
        else:
            vm.audio_stats["cache_hits"] += 1
    except DECLINE:
        return None
    vm.charge(at, cost, size)
    plan.account_vectors(vm, frames - 1)
    for slot, (cell, _) in plan.writes.items():
        cell.value = plan.values[slot]
    vm.audio_stats["optimized_events"] += 1
    vm.numeric_stats["batches"] += 1
    vm.numeric_stats["calls"] += frames - 1
    return pcm
