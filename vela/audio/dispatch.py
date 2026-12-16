"""Select a renderer for each sound event, including incremental builds."""

from weakref import WeakKeyDictionary

from .core import events
from .core.sampling import sample_callback
from .extend.api import Wave


def _sample(vm, fn, frames, rate, at):
    # Calls to a library wave nested inside a VELA callback share a reader
    # only within this event. The next event starts with fresh DSP state.
    previous, vm.audio_readers = vm.audio_readers, WeakKeyDictionary()
    try:
        if isinstance(fn, Wave):
            from .extend.graph import render

            return render(vm, fn, frames, rate, at)
        return sample_callback(vm, fn, frames, rate, at)
    finally:
        vm.audio_readers = previous


def _render(vm, fn, frames, rate, at):
    if getattr(vm, "store", None) is not None and not (vm.cancel or vm.on_step):
        from ..incremental.sound import samples

        return samples(vm, fn, frames, rate, at, _sample)
    return _sample(vm, fn, frames, rate, at)


def emit_sound(vm, stmt, env, sink):
    events.emit_sound(vm, stmt, env, sink, _render)
