"""Evaluate sound declarations and commit each event to the active batch."""

import math
from fractions import Fraction

from ...common.errors import VelaError
from ...common.time_marks import time_marks
from ...vm.values import DECIMAL
from .pcm import TRACK_COUNT, AudioEvent


def _seconds(value):
    if isinstance(value, float):
        return value
    if isinstance(value, str):
        text = value.strip()
        ms = text.endswith("ms")
        number = text[:-2] if ms else text.removesuffix("s")
        if DECIMAL.fullmatch(number):
            return float(number) / (1000 if ms else 1)
    return math.nan


def frame_at(seconds, rate, *, offset=0):
    """Round once on the global grid, adding external decimal times exactly.

    For example .175 * 44100 in binary64 lands just below 7717.5. Form the
    product before converting back to Number for the language's rounding rule.
    """
    time = Fraction(str(seconds))
    if offset:
        time += Fraction(str(offset))
    return math.floor(float(time * rate) + 0.5)


def _frame(vm, value, at, name, inherited=False):
    rate = vm.audio_options.sample_rate
    if isinstance(value, str):
        vm.charge(at, 1 + len(value) // 64)
    seconds = _seconds(value)
    if math.isfinite(seconds) and seconds >= 0:
        if not math.isfinite(seconds * rate):
            raise vm.exceeded(at, "audio_frames", int(seconds) * rate)
        frame = frame_at(seconds, rate)
        if frame or name == "begin":
            return frame
    if inherited:
        exc = VelaError(at, "无法继承 !timeline 的 begin，请显式指定声音开始时间", "E_AUDIO_TIMING")
    else:
        message = "begin 需要非负时间" if name == "begin" else "声音时长需要至少一个采样帧"
        exc = VelaError(at, message, "E_AUDIO_TIME")
    exc.details.update(parameter=name, sample_rate=rate)
    if isinstance(value, (str, float)):
        exc.details["declared"] = str(value)[:100]
    raise exc


def _track_id(vm, value, at):
    if isinstance(value, str):
        vm.charge(at, 1 + len(value) // 64)
        if DECIMAL.fullmatch(value):
            value = float(value)
    if isinstance(value, float) and value.is_integer() and 0 <= value < TRACK_COUNT:
        return int(value)
    exc = VelaError(at, f"声轨编号需要 0 到 {TRACK_COUNT - 1} 的整数", "E_SOUND_SYNTAX")
    exc.details["parameter"] = "track"
    raise exc


def _parameters(vm, stmt, env, timeline):
    positional = []
    begin = None
    marks = None
    fields = stmt.args[1]
    duration_index = sum(kind == "arg" for kind, _, _ in fields) - 2
    for key, value, at in vm.fields(fields, env):
        if key is None:
            if len(positional) == duration_index and isinstance(value, list):
                # Freeze before evaluating the waveform or later fields.
                try:
                    marks = time_marks(vm, value, at, "E_AUDIO_TIME")
                except VelaError as exc:
                    exc.details.update(parameter="duration", sample_rate=vm.audio_options.sample_rate)
                    raise
            positional.append((value, at))
        elif key.value == "begin" and begin is None:
            begin = (value, at)
        else:
            exc = key.error("!sound 只接受一个具名参数 begin", "E_SOUND_SYNTAX")
            exc.details["parameter"] = key.value
            raise exc
    if len(positional) not in (2, 3):
        raise VelaError(stmt.at, "!sound 需要 [声轨编号] 时长 波形函数", "E_SOUND_SYNTAX")
    track = _track_id(vm, *positional[0]) if len(positional) == 3 else 0
    if marks is not None:
        if begin is not None:
            raise VelaError(begin[1], "声音时间标记不能与 begin 同用", "E_AUDIO_TIMING")
        begin = marks[0], positional[-2][1]
    start = _frame(vm, *begin, "begin") if begin else 0
    if timeline:
        for attr in timeline.defaults:
            if attr.name == "begin" and begin is None:
                start = _frame(vm, attr.value, attr.offset, "begin", inherited=True)
            if attr.name in ("repeatDur", "end") or (
                attr.name == "repeatCount" and _seconds(attr.value) != 1
            ):
                exc = VelaError(attr.offset, "声音不继承重复或结束条件，请用循环排列声音", "E_AUDIO_TIMING")
                exc.details["parameter"] = attr.name
                raise exc
    (duration, at), (fn, wave_at) = positional[-2:]
    if not vm.is_callable(fn):
        raise VelaError(wave_at, "!sound 的最后一个位置参数需要波形函数", "E_AUDIO_SAMPLE")
    if marks is not None:
        frames = _frame(vm, marks[-1], at, "duration") - start
        if frames <= 0:
            exc = VelaError(at, "声音时间标记需覆盖至少一个采样帧", "E_AUDIO_TIME")
            exc.details.update(parameter="duration", sample_rate=vm.audio_options.sample_rate)
            raise exc
        return track, start, frames, fn
    return track, start, _frame(vm, duration, at, "duration"), fn


def emit_sound(vm, stmt, env, sink, render):
    """The event is local to this batch, even for macros with no XML nodes."""
    at, index = stmt.at, vm.audio_event_count
    track = None
    start = 0
    try:
        track, start, frames, fn = _parameters(vm, stmt, env, sink.timeline)
        if index + 1 > vm.limits.audio_events:
            raise vm.exceeded(at, "audio_events", index + 1)
        if start + frames > vm.limits.audio_frames:
            raise vm.exceeded(at, "audio_frames", start + frames)
        skip = vm.audio_dependencies is not None and vm.audio_dependencies.can_skip(stmt, fn)
        if not skip and vm.audio_sample_count + frames > vm.limits.audio_samples:
            raise vm.exceeded(at, "audio_samples", vm.audio_sample_count + frames)
        # Keep the declaration in its original batch even without a PCM buffer.
        vm.charge(at, size=192 + len(vm.stack) * 8 + (0 if skip else frames * 8))
        vm.audio_event_count += 1
        channels = pcm = None
        if not skip:
            vm.audio_sample_count += frames
            channels, pcm = render(vm, fn, frames, vm.audio_options.sample_rate, at)
            if vm.audio_dependencies is not None:
                pcm = None
    except VelaError as exc:
        exc.details["event_index"] = index
        if track is not None:
            exc.details["track"] = track
        if "sample_index" in exc.details:
            exc.details["global_frame"] = start + exc.details["sample_index"]
        raise
    event = AudioEvent(index, at, track, start, frames, channels, pcm, tuple(vm.stack))
    sink.events.append(event)
    vm.event(
        "sound", "!sound", at, event_index=index, track=track, start_frame=start,
        frames=frames, channels=channels, calls=event.calls, status="skipped" if skip else "sampled",
    )
