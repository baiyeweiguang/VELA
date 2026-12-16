"""Mix committed events in order and report final levels."""

import hashlib
import sys
from array import array

from ...common.errors import VelaError
from .pcm import AudioBuffer


def _clip_error(events, position, peak, rate):
    frame, channel = divmod(position, 2)
    active = [
        e for e in events if e.start <= frame < e.start + e.frames
        and e.pcm[(frame - e.start) * e.channels + channel % e.channels] != 0
    ]
    event = active[-1]
    exc = VelaError(event.at, "Mix exceeds [-1,1]. Reduce the amplitude or select clip=hard", "E_AUDIO_CLIP")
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
        from ...incremental.sound import mix_key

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
