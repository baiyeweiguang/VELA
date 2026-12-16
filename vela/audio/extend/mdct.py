"""Decode VELA's grouped, quantized MDCT spectra into a mono waveform."""

import math
from array import array
from collections import deque
from collections.abc import Callable
from dataclasses import dataclass
from fractions import Fraction
from heapq import merge
from itertools import groupby
from operator import itemgetter

from ...common.errors import VelaError
from ...common.rotation import sincos
from ...vm.builtins import Native
from .. import backend
from .dsp import noise


@dataclass(frozen=True)
class Waveform(Native):
    sample: Callable


def _require(ok, at, message):
    if not ok:
        raise VelaError(at, "mdct " + message, "E_TYPE")


def _integer(x, low=0):
    return isinstance(x, float) and x.is_integer() and low <= x < 2**53


def _finite(x):
    return isinstance(x, float) and math.isfinite(x)


def _gain(db, at):
    # Finite operands can sum to -inf, which exponentiation turns into zero.
    _require(math.isfinite(db), at, "Total gain in dB must be finite")
    try:
        value = 10.0 ** (db / 20)
    except OverflowError:
        value = math.inf
    _require(math.isfinite(value), at, "Gain is out of range")
    return value


def _frame(vm, frame, base, hop, quant, at):
    _require(isinstance(frame, list) and frame and _finite(frame[0]), at,
             "Expected a frame of the form [gainOffsetDb,...runs]")
    vm.charge(at, len(frame), 96 + 8 * len(frame))
    gain = _gain(base + frame[0], at)
    weights = {}
    for run in frame[1:]:
        _require(isinstance(run, list) and len(run) >= 2 and _integer(run[0]), at,
                 "Expected a run of the form [k,...q]")
        k = int(run[0])
        _require(k + len(run) - 1 <= hop, at, "Bin run exceeds the frame bounds")
        vm.charge(at, len(run), len(run) * 112)
        for q in run[1:]:
            _require(_integer(q, -quant) and q <= quant, at, "Quantized coefficients must be integers in [-quant,quant]")
            _require(k not in weights, at, "Bin runs within a frame cannot overlap")
            x = q / quant
            weights[k] = gain * x * abs(x)
            k += 1
    return weights


def _bands(vm, bands, hop, at):
    vm.charge(at, len(bands), len(bands) * 96)
    intervals = []
    for band in bands:
        _require(isinstance(band, list) and len(band) >= 3, at, "Expected a band of the form [lo,hi,...points]")
        lo, hi = band[:2]
        _require(_integer(lo) and _integer(hi) and lo < hi <= hop, at,
                 "Band limits must satisfy 0 <= lo < hi <= hop")
        vm.charge(at, len(band), len(band) * 8)
        points = band[2:]
        last = -1
        for point in points:
            _require(isinstance(point, list) and len(point) == 2
                     and _integer(point[0]) and _finite(point[1]), at,
                     "Band control points must have the form [frame,db]")
            _require(point[0] > last, at, "Band control point frame indices must be strictly increasing")
            last = point[0]
        intervals.append((int(lo), int(hi), points))
    intervals.sort(key=lambda item: item[0])
    end = 0
    for lo, hi, _ in intervals:
        _require(lo >= end, at, "Noise bands within a group cannot overlap")
        end = hi
    return intervals


def _levels(lo, hi, points):
    """Interpolate in dB. Visit shared knots exactly once, including a lone knot."""
    first, a = points[0]
    yield int(first), lo, hi, a
    for last, b in points[1:]:
        for i in range(int(first) + 1, int(last)):
            t = (i - first) / (last - first)
            yield i, lo, hi, (1 - t) * a + t * b
        yield int(last), lo, hi, b
        first, a = last, b


def _group(vm, index, group, hop, at):
    _require(isinstance(group, list) and len(group) in (3, 4), at,
             "A group requires [start,gainDb,frames] with an optional fourth array of bands")
    start, base, frames = group[:3]
    bands = group[3] if len(group) == 4 else []
    _require(_integer(start) and _finite(base), at, "Group start must be a nonnegative integer and gain must be finite")
    _require(isinstance(frames, list) and isinstance(bands, list), at, "frames and bands must be arrays")
    start = int(start)
    _require(start + len(frames) <= 2**53, at, "Absolute frame index exceeds the safe integer range")
    envelopes = []
    for lo, hi, points in _bands(vm, bands, hop, at):
        first, last = int(points[0][0]), int(points[-1][0])
        _require((start + last) * hop + hi <= 2**53, at, "Band noise index exceeds the safe integer range")
        # Charge the expanded envelope before traversing a possibly huge interval.
        count = (last - first + 1) * (hi - lo)
        vm.charge(at, count, 192 * count)
        envelopes.append(_levels(lo, hi, points))

    if not frames and not envelopes:
        return None
    # Reserve the group iterator and its merge entry. Stable merge puts
    # an explicit frame before its bands, skipping any gaps between them.
    vm.charge(at, size=1024)
    by_frame = itemgetter(0)
    events = merge(enumerate(frames), *envelopes, key=by_frame)
    return ((start + i, index, i, base, row) for i, row in groupby(events, by_frame))


def _spectrum(vm, m, base, row, hop, quant, at):
    weights = {}
    for event in row:
        if len(event) == 2:  # (frame index, explicit frame)
            weights = _frame(vm, event[1], base, hop, quant, at)
            continue
        _, lo, hi, db = event
        vm.charge(at, 0)
        level = _gain(base + db, at)
        values = {k: noise(m * hop + k, 42) for k in range(lo, hi) if not weights.get(k)}
        norm = math.sqrt(sum(x * x for x in values.values()))
        if norm:
            for k, x in values.items():
                weights[k] = level * (x / norm)
    return weights


def _sum_bin(values):
    try:
        return math.fsum(values)
    except OverflowError:
        # A partial sum can exceed binary64 even when later groups cancel it.
        return float(sum(map(Fraction, values)))


def _combine(vm, rows, hop, quant, at):
    """Combine groups before the inverse transform, one absolute frame at a time."""
    weights = {}
    overlaps = {}
    for m, index, i, base, row in rows:
        try:
            part = _spectrum(vm, m, base, row, hop, quant, at)
            if not weights:
                weights = part
                continue
            vm.charge(at, len(part), 128 * len(part))
            for k, value in part.items():
                if k not in weights:
                    weights[k] = value
                elif value:
                    if k not in overlaps:
                        overlaps[k] = [weights[k]]
                    overlaps[k].append(value)
        except VelaError as exc:
            exc.details.update(mdct_group=index, mdct_frame=i)
            raise
    for k, values in overlaps.items():
        try:
            weights[k] = _sum_bin(values)
        except OverflowError as exc:
            error = VelaError(at, "The sum of mdct spectral coefficients is out of range", "E_TYPE")
            error.details["mdct_bin"] = k
            raise error from exc
    # Zero coefficients, including exact cancellation, need no transform.
    if 0.0 in weights.values():
        weights = {k: value for k, value in weights.items() if value}
    return weights


def _indices(vm, at, n):
    # Table creation can take longer than a frame. Poll for cancellation
    # in bounded chunks even when the entire allocation is precharged.
    for start in range(0, n, 4096):
        vm.charge(at, 0)
        yield from range(start, min(start + 4096, n))


def _phasor(angle):
    sine, cosine = sincos(angle)
    return complex(cosine, sine)


class _Transform:
    """Windowed IMDCT via an unnormalized, positive-sign DFT of length 2H."""

    def __init__(self, vm, hop, at):
        self.n = n = 2 * hop
        self.radices = []
        factor, remaining = 2, n
        while factor * factor <= remaining:
            if remaining % factor:
                factor += 1
            else:
                self.radices.append(factor)
                remaining //= factor
        if remaining > 1:
            self.radices.append(remaining)
        self.cost = sum(1 if r == 2 else r for r in self.radices)
        vm.charge(at, 4 * n, 128 * n)
        # Factor cos(pi/H * (r+.5+H/2) * (k+.5)) into input rotation,
        # exp(2*pi*i*r*k/n), and output rotation. Fold in the sine window.
        unit = math.pi / n
        self.roots = [_phasor(2 * unit * j) for j in _indices(vm, at, n)]
        self.pre = [
            _phasor(unit * (((hop + 1) * k) % (2 * n))) for k in _indices(vm, at, hop)
        ]
        self.post = [
            _phasor(unit * (r + .5 + hop / 2)) * sincos(unit * (r + .5))[0]
            for r in _indices(vm, at, n)
        ]

    def apply(self, vm, weights, at):
        n = self.n
        # A few isolated tones can be cheaper than even one full FFT,
        # especially when the user chooses a hop with a large prime factor.
        if len(weights) < self.cost:
            vm.charge(at, n * (1 + len(weights)), n * (48 + 32 * len(weights)))
            values = [0j] * n
            for k in sorted(weights):
                vm.charge(at, 0)
                z = weights[k] * self.pre[k]
                for r in range(n):
                    values[r] += z * self.roots[k * r % n]
            return values

        vm.charge(at, n * (1 + self.cost), n * (80 + 32 * len(self.radices)))
        values = [0j] * n
        for k, value in weights.items():
            values[k] = value * self.pre[k]
        if backend.inverse is not None:
            return backend.inverse(values)
        scratch = [0j] * n
        # Stockham FFT. Use butterflies for the common radix-2 case and
        # small DFTs for the remaining factors (e.g. hop=160 or 441).
        size = 1
        for radix in self.radices:
            vm.charge(at, 0)
            stride = n // (radix * size)
            for start in range(0, n // radix, size):
                if radix == 2:
                    for j in range(size):
                        a = values[start + j]
                        b = values[start + j + n // 2] * self.roots[j * stride]
                        scratch[2 * start + j] = a + b
                        scratch[2 * start + j + size] = a - b
                else:
                    for j in range(radix * size):
                        if radix >= 128 and not j % 128:
                            vm.charge(at, 0)
                        offset = start + j % size
                        scratch[radix * start + j] = sum(
                            values[offset + k * (n // radix)] * self.roots[k * j * stride % n]
                            for k in range(radix)
                        )
            values, scratch = scratch, values
            size *= radix
        return values

    def add(self, vm, m, weights, blocks, at):
        hop = self.n // 2
        values = self.apply(vm, weights, at)
        # Frame 0 is centered on the event origin. Discard its negative half.
        for block in range(max(0, m - 1), m + 1):
            if block not in blocks:
                vm.charge(at, hop, 192 + 8 * hop)
                blocks[block] = array("d", [0]) * hop
            dest = blocks[block]
            start = hop if block == m else 0
            for j in range(hop):
                r = start + j
                dest[j] += (values[r] * self.post[r]).real


def decode(vm, spectra, hop, at):
    """Consume the frozen spectra once, releasing each row as PCM replaces it."""
    blocks = {}
    transform = None
    while spectra:
        m, weights = spectra.popleft()
        try:
            if transform is None:
                transform = _Transform(vm, hop, at)
            transform.add(vm, m, weights, blocks, at)
        except VelaError as exc:
            exc.details["mdct_absolute_frame"] = m
            raise
    return blocks


def prepare(vm, data, at):
    """Validate and snapshot spectral values now. Defer the IMDCT until playback."""
    _require(isinstance(data, list) and data, at, "Expected [[rate,hop,quant],...groups]")
    header = data[0]
    _require(isinstance(header, list) and len(header) == 3 and all(_integer(x, 1) for x in header),
             at, "rate, hop and quant must be positive integers")
    rate, hop, quant = map(int, header)
    vm.capacity(2 * hop, at, 0)
    vm.charge(at, len(data), 256 + len(data) * 8)
    groups = []
    for index, group in enumerate(data[1:]):
        try:
            stream = _group(vm, index, group, hop, at)
            if stream is not None:
                groups.append(stream)
        except VelaError as exc:
            exc.details["mdct_group"] = index
            raise

    spectra = deque()
    by_frame = itemgetter(0)
    # Consume all iterators here: they still refer to mutable source arrays.
    # Sparse coefficient maps are owned by this wave and charged by _combine.
    for m, rows in groupby(merge(*groups, key=by_frame), by_frame):
        try:
            weights = _combine(vm, rows, hop, quant, at)
            if weights:
                vm.charge(at, 0, 80)
                spectra.append((m, weights))
        except VelaError as exc:
            exc.details["mdct_absolute_frame"] = m
            raise

    end = (spectra[-1][0] + 1) * hop if spectra else 0
    blocks = None

    def sample(runtime, seconds, call_at):
        nonlocal blocks
        _require(_finite(seconds), call_at, "The waveform expects a finite local time in seconds")
        x = seconds * rate
        if x < 0 or x >= end:
            return 0.0
        if blocks is None:
            if getattr(runtime, "store", None) is not None and not (runtime.cancel or runtime.on_step):
                from ...incremental.sound import inverse

                blocks = inverse(runtime, spectra, hop, at, decode)
            else:
                blocks = decode(runtime, spectra, hop, at)
        i = int(x)
        block, offset = divmod(i, hop)
        row = blocks.get(block)
        left = row[offset] if row is not None else 0.0
        if offset + 1 == hop:
            row, offset = blocks.get(block + 1), -1
        right = row[offset + 1] if row is not None else 0.0
        t = x - i
        return left * (1 - t) + right * t

    return sample
