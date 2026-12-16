"""Sample ordinary waveform callbacks and validate float32 PCM output."""

import math
from array import array

from ...common.errors import VelaError


def append_sample(pcm, value, at, channel):
    if isinstance(value, float):
        pcm.append(value)
        if math.isfinite(pcm[-1]):
            return
    exc = VelaError(at, "Audio samples must be finite numbers representable as float32", "E_AUDIO_SAMPLE")
    exc.details["channel"] = channel
    raise exc


def sample_callback(vm, fn, frames, rate, at):
    plan = None
    if vm.numeric_enabled:
        from . import kernel

        plan = kernel.prepare(vm, fn)
        before = vm.steps, vm.allocated
    pcm = array("f")
    channels = 0
    for n in range(frames):
        try:
            value = vm.call(fn, [n / rate, float(n)], at)
            stereo = isinstance(value, list)
            if not n:
                channels = 2 if stereo else 1
            if stereo != (channels == 2) or (stereo and len(value) != 2):
                raise VelaError(at, "The waveform must consistently return numbers or [L,R] pairs", "E_AUDIO_SAMPLE")
            if stereo:
                append_sample(pcm, value[0], at, 0)
                append_sample(pcm, value[1], at, 1)
            else:
                append_sample(pcm, value, at, 0)
        except VelaError as exc:
            exc.details.update(sample_index=n, sample_time=n / rate)
            raise
        if not n and plan is not None:
            # Frame zero is committed once, including any nested VM calls.
            # If the numeric tail declines, continue here at frame one.
            rendered = kernel.try_sample(vm, plan, frames, rate, at, pcm, before)
            if rendered is not None:
                return channels, rendered
    return channels, pcm
