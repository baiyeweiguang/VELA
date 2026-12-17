"""Reference DSP kernels for std:audio. All state is local to a rendering."""

import math
from array import array
from bisect import bisect_right
from operator import itemgetter

from ...vm.values import splitmix64


def noise(n, seed=0):
    """Indexed noise shares the random mixer, never its mutable state."""
    for x in (n, seed):
        if type(x) not in (int, float) or not 0 <= x < 2**53 or int(x) != x:
            raise ValueError("The noise index and seed must be nonnegative safe integers")
    return 2 * splitmix64(int(n) + 1, int(seed)) - 1


def _blep(p, step):
    """Second-order polynomial correction at a unit-period discontinuity."""
    if p < step:
        x = p / step - 1
        return -x * x
    if p > 1 - step:
        x = (p - 1) / step + 1
        return x * x
    return 0.0


def _blamp(p, step):
    # Integral of the BLEP, applied where a triangle changes slope.
    x = max(0.0, 1 - min(p, 1 - p) / step)
    return x * x * x


def _osc(op, phase, step, duty):
    if op == "sine":
        return math.sin(math.tau * phase)
    if op == "saw":
        return 2 * phase - 1 - _blep(phase, step)
    if op == "square":
        edge = phase - duty
        level = 1.0 if edge < 0 else -1.0
        return level + _blep(phase, step) - _blep(edge + 1 if edge < 0 else edge, step)
    y = 1 - 4 * abs(phase - .5)
    if not step:
        return y
    edge = phase + .5 if phase < .5 else phase - .5
    return y + (4 * step / 3) * (_blamp(phase, step) - _blamp(edge, step))


def _filter(op, state, x, k, a1, a2, a3):
    """Trapezoidal state variable filter, one pair of integrators per channel."""
    v3 = x - state[1]
    v1 = a1 * state[0] + a2 * v3
    v2 = state[1] + a2 * state[0] + a3 * v3
    state[0] = 2 * v1 - state[0]
    state[1] = 2 * v2 - state[1]
    if not math.isfinite(state[0]) or not math.isfinite(state[1]):
        raise ValueError("Filter state is no longer finite")
    if op == "lowpass":
        return v2
    if op == "bandpass":
        return k * v1
    if op == "notch":
        return x - k * v1
    return x - k * v1 - v2


def _pink(seed):
    # Voss-McCartney rows updated at octave intervals, plus a full-rate source.
    rows = [noise(i, seed) for i in range(12)]

    def pink(s, n, values):
        counter = n + 1
        i = ((counter & -counter).bit_length() - 1) % 12
        rows[i] = noise(12 + 2 * n, seed)
        total = 0.0
        for row in rows:
            total += row
        return (total + noise(13 + 2 * n, seed)) / 13

    return pink


def _compressor(args, rate):
    _, threshold, ratio, attack, release = args
    a = math.exp(-1 / (attack * rate)) if attack else 0.0
    r = math.exp(-1 / (release * rate)) if release else 0.0
    slope = 1 / ratio - 1
    gain = 1.0

    def compress(s, n, values):
        nonlocal gain
        x = values[0]
        peak = max(abs(x[0]), abs(x[1])) if isinstance(x, tuple) else abs(x)
        excess = 20 * math.log10(peak) - threshold if peak else 0.0
        target = math.pow(10, slope * excess / 20) if excess > 0 else 1.0
        gain = target + (gain - target) * (a if target < gain else r)
        return _scale(x, gain)

    return compress


def _comb(length, feedback):
    buf = array("d", [0.0]) * length
    pos = 0

    def process(x):
        nonlocal pos
        wet = buf[pos]
        buf[pos] = x + feedback * wet
        if not math.isfinite(buf[pos]):
            raise ValueError("Delay line state is no longer finite")
        pos += 1
        if pos == length:
            pos = 0
        return wet

    return process


def _delay(op, args, rate):
    if op == "delay":
        _, time, feedback, mix = args
        lines = [_comb(max(1, int(rate * time + .5)), feedback)]
    else:
        _, decay, mix = args
        # Four parallel feedback lines, each with a -60 dB decay at 'decay' seconds.
        lines = []
        for seconds in (.0297, .0371, .0411, .0437):
            length = int(rate * seconds + .5)
            lines.append(_comb(length, math.exp(math.log(.001) * length / (decay * rate))))

    def process(x):
        wet = 0.0
        for line in lines:
            wet += line(x)
        return x * (1 - mix) + (wet / len(lines)) * mix

    return process


def _scale(x, gain):
    if isinstance(x, tuple):
        return x[0] * gain, x[1] * gain
    return x * gain


def _mix(s, n, values):
    left = right = 0.0
    stereo = False
    for x in values:
        if isinstance(x, tuple):
            stereo = True
            left += x[0]
            right += x[1]
        else:
            left += x
            right += x
    return (left, right) if stereo else left


def _adsr(s, args):
    duration, attack, decay, sustain, release = args
    if s < 0 or s >= duration:
        return 0.0
    if s < attack:
        return s / attack
    if s < attack + decay:
        return 1 + (sustain - 1) * ((s - attack) / decay)
    if s < duration - release:
        return sustain
    return sustain * ((duration - s) / release)


def _fade(s, args):
    x, duration, attack, release = args
    if s < 0 or s >= duration:
        return _scale(x, 0.0)
    factor = min(1.0, s / attack if attack else 1.0, (duration - s) / release if release else 1.0)
    return _scale(x, factor)


def _envelope(s, points):
    if s <= points[0][0]:
        return points[0][1]
    if s >= points[-1][0]:
        return points[-1][1]
    i = bisect_right(points, s, key=itemgetter(0))
    t0, y0 = points[i - 1]
    t1, y1 = points[i]
    u = (s - t0) / (t1 - t0)
    return y0 * (1 - u) + y1 * u


def _sampler(data, source_rate, rate):
    frames = len(data)
    if isinstance(data, memoryview) and data.ndim == 2:
        def frame(i):
            return data[i, 0], data[i, 1]
    else:
        frame = data.__getitem__
    zero = (0.0, 0.0) if isinstance(frame(0), tuple) else 0.0

    def sample(s, n, values):
        # At the original rate, (n / rate) * rate can land just before n.
        if source_rate == rate and s == n / rate:
            return frame(n) if 0 <= n < frames else zero
        index = s * source_rate
        if index < 0 or index >= frames:
            return zero
        i = int(index)
        u = index - i
        a = frame(i)
        b = frame(i + 1) if i + 1 < frames else zero
        if isinstance(a, tuple):
            return a[0] * (1 - u) + b[0] * u, a[1] * (1 - u) + b[1] * u
        return a * (1 - u) + b * u

    return sample


def _oscillator(op, args, rate):
    phase = 0.0
    fixed = isinstance(args[0], float)

    def tick(s, n, values):
        nonlocal phase
        step = values[0] / rate
        if fixed:
            # Fixed oscillators are also valid at arbitrary times outside events.
            phase = s * values[0]
            if not math.isfinite(phase):
                raise ValueError("Oscillator phase is no longer finite")
            phase -= math.floor(phase)
        value = _osc(op, phase, step, values[1] if op == "square" else .5)
        if not fixed:
            phase += step
            phase -= math.floor(phase)
        return value

    return tick


def _svf(op, rate):
    left, right = [0.0, 0.0], [0.0, 0.0]
    frequency = resonance = None
    k = a1 = a2 = a3 = 0.0

    def tick(s, n, values):
        nonlocal frequency, resonance, k, a1, a2, a3
        x, freq, q = values
        if freq != frequency or q != resonance:
            frequency, resonance = freq, q
            g = math.tan(math.pi * freq / rate)
            k = 1 / q
            a1 = 1 / (1 + g * (g + k))
            a2 = g * a1
            a3 = g * a2
        if isinstance(x, tuple):
            return (_filter(op, left, x[0], k, a1, a2, a3),
                    _filter(op, right, x[1], k, a1, a2, a3))
        return _filter(op, left, x, k, a1, a2, a3)

    return tick


def _channels(process):
    def tick(s, n, values):
        x = values[0]
        if isinstance(x, tuple):
            return process(x[0]), process(x[1])
        return process(x)

    return tick


def _pan(s, n, values):
    x, p = values
    return x * math.sqrt((1 - p) / 2), x * math.sqrt((1 + p) / 2)


def make_kernel(op, args, data, rate):
    """Bind one node. tick(seconds, index, resolved arguments) returns a scalar or pair."""
    if op in ("sine", "saw", "square", "triangle"):
        return _oscillator(op, args, rate)
    if op == "white":
        return lambda s, n, values: noise(n, args[0])
    if op == "pink":
        return _pink(args[0])
    if op == "envelope":
        return lambda s, n, values: _envelope(s, data)
    if op == "adsr":
        return lambda s, n, values: _adsr(s, args)
    if op == "fade":
        return lambda s, n, values: _fade(s, values)
    if op == "gain":
        return lambda s, n, values: _scale(*values)
    if op == "pan":
        return _pan
    if op == "mix":
        return _mix
    if op == "stereo":
        return lambda s, n, values: (values[0], values[1])
    if op in ("lowpass", "highpass", "bandpass", "notch"):
        return _svf(op, rate)
    if op in ("delay", "reverb"):
        left = _delay(op, args, rate)
        right = _delay(op, args, rate)

        def tick(s, n, values):
            x = values[0]
            return (left(x[0]), right(x[1])) if isinstance(x, tuple) else left(x)

        return tick
    if op == "compress":
        return _compressor(args, rate)
    if op == "limit":
        ceiling = args[1]
        return _channels(lambda x: min(ceiling, max(-ceiling, x)))
    if op == "distort":
        drive = args[1]
        return _channels(lambda x: math.tanh(x * drive))
    if op == "sample":
        return _sampler(data, args[0], rate)
    raise ValueError(f"Unknown audio node {op}")
