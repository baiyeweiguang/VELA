"""Render a fixed-cost numeric plan, committing sampled state only on success."""

from array import array
from math import isfinite

from .numeric import DECLINE, Fallback, Plan
from .runtime import Closure


def _render(plan, frames, rate, first):
    r = plan.values
    pcm = array("f", first if plan.vector else [first])
    if not all(map(isfinite, pcm)):
        raise Fallback
    for n in range(1, frames):
        r[0], r[1] = n / rate, float(n)
        for dst, evaluate in plan.ops:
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


def try_sample(vm, fn, frames, sample_rate, at):
    """Return (channels, PCM) or decline without committing any VM charges."""
    if not isinstance(fn, Closure) or vm.cancel is not None:
        return None
    steps, allocated = vm.steps, vm.allocated
    try:
        plan = Plan(vm, fn, [0.0, 0.0], batch=True)
        if plan.vector and len(plan.outputs) != 2:
            raise Fallback
        # Run the first sample in the real VM for exact metering. Until the
        # entire render succeeds the caller must see the original cell values.
        saved = [(cell, cell.value) for cell, _ in plan.writes.values()]
        try:
            first = vm.call(fn, [0.0, 0.0], at)
            for slot, (cell, _) in plan.writes.items():
                plan.values[slot] = cell.value
        finally:
            for cell, value in saved:
                cell.value = value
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
        vm.steps, vm.allocated = steps, allocated
        return None
    vm.charge(at, cost, size)
    for slot, (cell, _) in plan.writes.items():
        cell.value = plan.values[slot]
    vm.audio_stats["optimized_events"] += 1
    vm.numeric_stats["batches"] += 1
    vm.numeric_stats["calls"] += frames - 1
    return len(plan.outputs), pcm
