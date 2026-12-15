"""Finite sound events. Sample at declaration, mix after the last successful commit."""

from __future__ import annotations

import hashlib
import math
import sys
from array import array
from dataclasses import dataclass
from fractions import Fraction
from weakref import WeakKeyDictionary

from .model import VelaError
from .stdaudio import Wave
from .time_marks import time_marks
from .values import DECIMAL, splitmix64

TRACK_COUNT = 256


@dataclass(frozen=True)
class AudioOptions:
    sample_rate: int = 48_000
    channels: int = 2
    clip: str = "error"
    tracks: tuple[int, ...] = ()  # Empty selects the full mix.

    def __post_init__(self):
        if type(self.sample_rate) is not int or self.sample_rate not in (44_100, 48_000):
            raise ValueError("sample_rate 需要 44100 或 48000")
        if type(self.channels) is not int or self.channels != 2:
            raise ValueError("channels 需要 2")
        if self.clip not in ("error", "hard"):
            raise ValueError("clip 需要 error 或 hard")
        if not isinstance(self.tracks, (tuple, list)) or any(
            type(t) is not int or not 0 <= t < TRACK_COUNT for t in self.tracks
        ):
            raise ValueError(f"tracks 需要 0 到 {TRACK_COUNT - 1} 的整数序列")
        object.__setattr__(self, "tracks", tuple(sorted(set(self.tracks))))


@dataclass(frozen=True)
class AudioBuffer:
    """Read-only interleaved little-endian float32 mix, starting at scene time zero."""

    sample_rate: int
    channels: int
    frames: int
    pcm: bytes

    def __post_init__(self):
        AudioOptions(self.sample_rate, self.channels)
        if type(self.frames) is not int or self.frames < 0:
            raise ValueError("frames 需要非负整数")
        if not isinstance(self.pcm, bytes) or len(self.pcm) != self.frames * self.channels * 4:
            raise ValueError("PCM 需要与帧数和声道数匹配的 float32 字节串")


@dataclass(frozen=True)
class AudioEvent:
    index: int
    at: int
    track: int
    start: int
    frames: int
    channels: int | None
    pcm: array | None
    calls: tuple


def noise(n, seed=0):
    """Indexed noise shares the random mixer, never its mutable state."""
    for x in (n, seed):
        if type(x) not in (int, float) or not 0 <= x < 2**53 or int(x) != x:
            raise ValueError("noise 的序号和种子需要非负安全整数")
    return 2 * splitmix64(int(n) + 1, int(seed)) - 1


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


def _append(pcm, value, at, channel):
    if isinstance(value, float):
        pcm.append(value)
        if math.isfinite(pcm[-1]):
            return
    exc = VelaError(at, "声音采样值需要可表示为 float32 的有限数", "E_AUDIO_SAMPLE")
    exc.details["channel"] = channel
    raise exc


def _sample(vm, fn, frames, rate, at):
    # Calls to a library wave nested inside a VELA callback share a reader
    # only within this event. The next event starts with fresh DSP state.
    previous, vm.audio_readers = vm.audio_readers, WeakKeyDictionary()
    try:
        if isinstance(fn, Wave):
            from .audio_plan import render

            return render(vm, fn, frames, rate, at)
        return _sample_callback(vm, fn, frames, rate, at)
    finally:
        vm.audio_readers = previous


def _sample_callback(vm, fn, frames, rate, at):
    plan = None
    if vm.optimization:
        from . import audio_kernel

        plan = audio_kernel.prepare(vm, fn)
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
                raise VelaError(at, "波形返回值须始终为数值或始终为 [L,R]", "E_AUDIO_SAMPLE")
            if stereo:
                _append(pcm, value[0], at, 0)
                _append(pcm, value[1], at, 1)
            else:
                _append(pcm, value, at, 0)
        except VelaError as exc:
            exc.details.update(sample_index=n, sample_time=n / rate)
            raise
        if not n and plan is not None:
            # Frame zero is committed once, including any nested VM calls.
            # If the numeric tail declines, continue here at frame one.
            rendered = audio_kernel.try_sample(vm, plan, frames, rate, at, pcm, before)
            if rendered is not None:
                return channels, rendered
    return channels, pcm


def emit_sound(vm, stmt, env, sink):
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
            if getattr(vm, "store", None) is not None and not (vm.cancel or vm.on_step):
                from .incremental.sound import samples

                channels, pcm = samples(vm, fn, frames, vm.audio_options.sample_rate, at, _sample)
            else:
                channels, pcm = _sample(vm, fn, frames, vm.audio_options.sample_rate, at)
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


def _clip_error(events, position, peak, rate):
    frame, channel = divmod(position, 2)
    active = [
        e for e in events if e.start <= frame < e.start + e.frames
        and e.pcm[(frame - e.start) * e.channels + channel % e.channels] != 0
    ]
    event = active[-1]
    exc = VelaError(event.at, "混音峰值超出 [-1,1]，请降低振幅或选择 clip=hard", "E_AUDIO_CLIP")
    exc.stack = event.calls
    exc.origin = ("!sound", event.at)
    sample = frame - event.start
    exc.details.update(
        event_index=event.index, track=event.track, sample_index=sample, sample_time=sample / rate,
        global_frame=frame, channel=channel, peak=peak,
        related_events=[e.index for e in active[-12:]],
    )
    return exc


_BLOCK = 4096


def _mix_charge(vm, event, steps, size=0):
    try:
        vm.charge(event.at, steps, size)
    except VelaError as exc:
        exc.stack, exc.origin = event.calls, ("!sound", event.at)
        exc.details.update(event_index=event.index, track=event.track)
        raise


def audio_summary(vm, events):
    options = vm.audio_options
    vm.audio_stats.update(
        sample_rate=options.sample_rate, channels=options.channels, clip=options.clip,
        tracks=sorted({e.track for e in events}), selected_tracks=list(options.tracks) or None,
        event_count=len(events), sample_calls=vm.audio_sample_count, frames=0,
        pcm_bytes=0, pcm_sha256=None, peak=0.0, clipped_frames=0,
    )
    if vm.audio_dependencies is not None and events:
        vm.audio_stats.update(peak=None, clipped_frames=None,
                              skipped_events=sum(e.channels is None for e in events))


def mix_audio(vm, events):
    """Sum source float32s in commit order. Only the final binary64 peak matters."""
    options = vm.audio_options
    stats = vm.audio_stats
    if not events:
        return None
    # All tracks share the full timeline. Selection affects mixing only, never
    # callback side effects, sample clocks or the order of floating-point sums.
    last = max(events, key=lambda e: e.start + e.frames)
    frames = last.start + last.frames
    selected = set(options.tracks)
    # One float32 output plus its frozen byte copy. Bin events in commit order
    # so sparse timelines never need a full-length binary64 accumulator.
    _mix_charge(vm, last, frames, frames * 16)
    blocks = {}
    for event in events:
        if selected and event.track not in selected:
            continue
        first = event.start // _BLOCK
        end = (event.start + event.frames - 1) // _BLOCK + 1
        _mix_charge(vm, event, 0, (end - first) * 8)
        for index in range(first, end):
            blocks.setdefault(index, []).append(event)

    peak, clipped, position = 0.0, 0, 0
    samples = array("f", [0]) * (2 * frames)
    store = getattr(vm, "store", None) if not (vm.cancel or vm.on_step) else None
    if store:
        from .incremental.sound import mix_key

    for index in sorted(blocks):
        first = index * _BLOCK
        stop = min(first + _BLOCK, frames)
        # Charge both the binary64 block and the rounded float32 slice.
        _mix_charge(vm, blocks[index][0], 0, 128 + (stop - first) * 24)
        if store:
            key = mix_key(options.clip, first, stop, blocks[index])
            cached = store.product(key)
            if cached:
                for event in blocks[index]:
                    start = max(first, event.start)
                    _mix_charge(vm, event, min(stop, event.start + event.frames) - start)
                data, (block_peak, count) = cached
                samples[2 * first : 2 * stop] = array("f", data)
                peak = max(peak, block_peak)
                clipped += count
                continue
            previous = clipped
        block = array("d", [0]) * (2 * (stop - first))
        for event in blocks[index]:
            start = max(event.start, first)
            end = min(event.start + event.frames, stop)
            _mix_charge(vm, event, end - start)
            source, c = event.pcm, event.channels
            for i in range(start, end):
                j, k = 2 * (i - first), c * (i - event.start)
                block[j] += source[k]
                block[j + 1] += source[k + c - 1]

        block_peak = max(map(abs, block))
        if block_peak > peak:
            peak = block_peak
            if peak > 1:
                position = 2 * first + next(i for i, x in enumerate(block) if abs(x) == peak)
        if block_peak > 1:
            if options.clip == "error":
                continue
            for i in range(0, len(block), 2):
                if abs(block[i]) > 1 or abs(block[i + 1]) > 1:
                    clipped += 1
                    block[i] = max(-1, min(1, block[i]))
                    block[i + 1] = max(-1, min(1, block[i + 1]))
        rounded = array("f", block)
        samples[2 * first : 2 * stop] = rounded
        if store:
            store.put(key, "mix", key, rounded.tobytes(), [block_peak, clipped - previous])
    if peak > 1 and options.clip == "error":
        raise _clip_error(blocks[position // (2 * _BLOCK)], position, peak, options.sample_rate)
    if sys.byteorder == "big":
        samples.byteswap()
    pcm = samples.tobytes()
    stats.update(
        frames=frames, pcm_bytes=len(pcm), pcm_sha256=hashlib.sha256(pcm).hexdigest(),
        peak=peak, clipped_frames=clipped,
    )
    return AudioBuffer(options.sample_rate, options.channels, frames, pcm)
