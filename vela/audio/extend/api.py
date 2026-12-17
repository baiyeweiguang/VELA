"""std:audio constructors. Wave values describe a graph, not a running filter."""

from __future__ import annotations

import math
from dataclasses import dataclass

from ...common.errors import VelaError
from ...vm.binary import TypedArray
from ...vm.builtins import Native
from ...vm.values import UNDEFINED
from .dsp import noise

# Bump when an operation changes its result or logical budget.
REVISION = 3
OSCILLATORS = {"sine", "saw", "square", "triangle"}
FILTERS = {"lowpass", "highpass", "bandpass", "notch"}
# Argument kinds are shared by constructor and sample-time validation. Trailing
# optional values use ordinary VELA default-parameter semantics.
SIGNATURES = {
    "sine": ("freq", ()),
    "saw": ("freq", ()),
    "square": ("freq duty", (.5,)),
    "triangle": ("freq", ()),
    "white": ("seed", (0.,)),
    "pink": ("seed", (0.,)),
    "fade": ("wave duration attack release", (.005, .02)),
    "adsr": ("duration attack decay sustain release", ()),
    "envelope": ("table", ()),
    "gain": ("wave value", ()),
    "mix": ("wave", ()),
    "pan": ("mono position", ()),
    "stereo": ("mono mono", ()),
    **{op: ("wave cutoff q", (.707 if op in ("lowpass", "highpass") else 1.,))
       for op in sorted(FILTERS)},
    "delay": ("wave delay feedback mix", (0., .5)),
    "reverb": ("wave rt60 mix", (1.5, .25)),
    "compress": ("wave threshold ratio positive positive", (-18., 4., .01, .1)),
    "limit": ("wave positive", (1.,)),
    "distort": ("wave positive", (1.,)),
    "sample": ("table rate", (None,)),
}
CONVERSIONS = {
    "hz": ("midi", lambda x: 440 * 2 ** ((x - 69) / 12)),
    "amp": ("db", lambda x: 10 ** (x / 20)),
    "db": ("positive", lambda x: 20 * math.log10(x)),
}
EXPORTS = {name: Native("std:audio." + name) for name in (*SIGNATURES, *CONVERSIONS)}
# Preserve the dispatcher identities used by the numeric optimizer and IMDCT.
EXPORTS.update(noise=Native("noise"), mdct=Native("mdct"))
PURE_NUMERIC = {EXPORTS[name].name for name in ("noise", *CONVERSIONS)}
# Only these arities are safe to lower as fixed-cost numeric operations.
NUMERIC = {("noise", 1): noise, ("noise", 2): noise}
PARAMS = {"freq", "duty", "value", "position", "cutoff", "q"}


@dataclass(frozen=True, eq=False)
class Wave(Native):
    op: str
    args: tuple
    data: tuple | memoryview | None
    sequential: bool


def finite(x):
    return type(x) is float and math.isfinite(x)


def valid(kind, x, rate):
    if not finite(x):
        return False
    if kind == "freq":
        return 0 <= x <= rate / 2
    if kind == "cutoff":
        return 0 < x < rate / 2
    if kind == "q":
        return .001 <= x <= 1000
    if kind == "duty":
        return 0 < x < 1
    if kind == "position":
        return -1 <= x <= 1
    if kind == "value":
        return True
    if kind in ("rate", "seed"):
        return x.is_integer() and (0 if kind == "seed" else 1) <= x < 2**53
    if kind in ("duration", "positive"):
        return x > 0
    if kind in ("attack", "decay", "release"):
        return x >= 0
    if kind in ("mix", "sustain"):
        return 0 <= x <= 1
    if kind == "feedback":
        return -1 < x < 1
    if kind == "delay":
        return 0 < x <= 10
    if kind == "rt60":
        return 0 < x <= 60
    if kind == "threshold":
        return -300 <= x <= 0
    if kind == "ratio":
        return x >= 1
    return False


def _table(vm, op, data, at):
    if not isinstance(data, list) or not data:
        raise VelaError(at, f"{op} expects a nonempty array", "E_TYPE")
    pairs = op == "envelope" or isinstance(data[0], list)
    vm.charge(at, len(data), (96 if pairs else 16) * len(data))
    if not pairs:
        if not all(map(finite, data)):
            raise VelaError(at, "sample requires finite samples with a consistent mono or stereo layout", "E_TYPE")
        return tuple(data)
    result = []
    for row in data:
        if not isinstance(row, list) or len(row) != 2 or not all(map(finite, row)):
            raise VelaError(at, f"Each {op} entry must contain two finite numbers", "E_TYPE")
        if op == "envelope" and (row[0] < 0 or result and row[0] <= result[-1][0]):
            raise VelaError(at, "Envelope times must be nonnegative and strictly increasing", "E_TYPE")
        result.append(tuple(row))
    return tuple(result)


def _pcm(data, channels, at):
    # The bridge has checked finiteness and metered the immutable input.
    # Use the shape to carry the channel count without unpacking the samples.
    if data.kind not in ("f", "d") or not data:
        raise VelaError(at, "sample expects a nonempty Float32Array or Float64Array", "E_TYPE")
    if channels is UNDEFINED:
        channels = 1.
    if not finite(channels) or channels not in (1, 2):
        raise VelaError(at, "sample channels must be 1 or 2", "E_TYPE")
    if channels == 1:
        return data.view
    if len(data) % 2:
        raise VelaError(at, "Stereo sample data must contain interleaved left and right pairs", "E_TYPE")
    return memoryview(data.data).cast(data.kind, shape=(len(data) // 2, 2))


def _check_call(vm, op, args, minimum, maximum, at):
    if not minimum <= len(args) <= maximum:
        raise VelaError(at, f"Incorrect number of arguments to {op}", "E_TYPE")
    vm.charge(at, maximum, 256 + 16 * maximum)


def _convert(op, x, at):
    kind, convert = CONVERSIONS[op]
    if not finite(x) or (kind == "positive" and x <= 0):
        raise VelaError(at, f"Invalid argument 1 ({kind}) to {op}", "E_TYPE")
    try:
        result = convert(x)
        if finite(result):
            return result
    except OverflowError:
        pass
    raise VelaError(at, f"{op} conversion produced a non-finite value", "E_TYPE")


def construct(vm, op, args, at):
    signature, defaults = SIGNATURES[op]
    kinds = signature.split()
    if op == "mix" and args:
        kinds *= len(args)
    required = len(kinds) - len(defaults)
    packed = op == "sample" and args and isinstance(args[0], TypedArray)
    _check_call(vm, op, args, required, 3 if packed else len(kinds), at)
    rate = vm.audio_options.sample_rate
    data = None
    values = []
    for i, kind in enumerate(kinds):
        x = args[i] if i < len(args) else UNDEFINED
        if x is UNDEFINED and i >= required:
            x = defaults[i - required]
            if x is None:
                x = float(rate)
        if kind == "table":
            if packed:
                data = _pcm(x, args[2] if len(args) == 3 else UNDEFINED, at)
            else:
                data = _table(vm, op, x, at)
            continue
        if kind in ("wave", "mono"):
            vm.require_callback(x, at)
        elif not (kind in PARAMS and vm.is_callable(x)) and not valid(kind, x, rate):
            raise VelaError(at, f"Invalid argument {i+1} ({kind}) to {op}", "E_TYPE")
        values.append(x)
    if op == "adsr":
        d, a, decay, _, r = values
        if a + decay + r > d and not math.isclose(a + decay + r, d, rel_tol=1e-15):
            raise VelaError(at, "The sum of adsr attack, decay and release times cannot exceed the duration", "E_TYPE")
    sequential = (
        op in FILTERS or op in ("pink", "delay", "reverb", "compress")
        or op in OSCILLATORS and not isinstance(values[0], float)
        or any(isinstance(x, Wave) and x.sequential for x in values)
    )
    wave = Wave(f"audio[{next(vm.waveform_ids)}]", op, tuple(values), data, sequential)
    vm.waveforms[wave.name] = wave
    return wave


def invoke(vm, name, args, at):
    """Dispatch public std:audio functions and callable waveform handles in both VMs."""
    v = args[0] if args else UNDEFINED
    if name.startswith("std:audio."):
        op = name.removeprefix("std:audio.")
        if op in CONVERSIONS:
            _check_call(vm, op, args, 1, 1, at)
            return _convert(op, v, at)
        return construct(vm, op, args, at)
    if name.startswith("audio["):
        from .graph import read

        return read(vm, vm.waveforms[name], args, at)
    if name == "mdct":
        from .mdct import Waveform, prepare

        if len(args) != 1:
            raise VelaError(at, "mdct expects one spectral data set", "E_TYPE")
        # Both VMs dispatch by name. The wave owns its spectra
        # and cached PCM. Neither side keeps the other alive.
        wave = Waveform(f"mdct[{next(vm.waveform_ids)}]", prepare(vm, v, at))
        vm.waveforms[wave.name] = wave
        return wave
    if name.startswith("mdct["):
        return vm.waveforms[name].sample(vm, v, at)
    if name == "noise":
        if not 1 <= len(args) <= 2:
            raise VelaError(at, "noise expects a sample index and an optional seed", "E_TYPE")
        try:
            return noise(*args)
        except ValueError as exc:
            raise VelaError(at, str(exc), "E_TYPE") from exc
    raise VelaError(at, f"Unknown audio function {name}", "E_TYPE")
