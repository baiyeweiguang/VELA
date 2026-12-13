"""Reproducible sine and cosine for VELA expressions and 3D rotations."""

import math
from functools import lru_cache

# floor((pi/2) * 2**1280). Even the largest finite binary64 input leaves
# 256 bits after quadrant reduction. Use just the leading 160 for small angles.
_HALF_PI_WIDE = int(
    "1"
    "921fb54442d18469898cc51701b839a252049c1114cf98e804177d4c76273644"
    "a29410f31c6809bbdf2a33679a748636605614dbe4be286e9fc26adadaa3848b"
    "c90b6aecc4bcfd8de89885d34c6fdad617feb96de80d6fdbdc70d7f6b5133f4b"
    "5d3e4822f8963fcc9250cca3d9c8b67b8400f97142c77e0b31b4906c38aba734"
    "d22c7f51fa499ebf06caba47b9475b2c38c5e6ac410aa5773daa520ee12d2cda",
    16,
)
_ONE = 1 << 160
_HALF_PI = _HALF_PI_WIDE >> 1120
_GRID = _ONE >> 7


def _reduce(angle):
    if angle < 2**24:
        quadrant = round(angle / (math.pi / 2))
        return quadrant, int(angle * _ONE) - quadrant * _HALF_PI
    numerator, denominator = angle.as_integer_ratio()
    scaled = numerator << (1280 - (denominator.bit_length() - 1))
    half = _HALF_PI_WIDE // 2
    quadrant, offset = divmod(scaled + half, _HALF_PI_WIDE)
    return quadrant, (offset - half) >> 1120


def _series(x, sine):
    """Fixed-point Taylor series on [-pi/4, pi/4]."""
    order = int(sine)
    term = result = x if sine else _ONE
    square = x * x  # 320 fractional bits
    while abs(term) > 1:
        order += 2
        term = -((term * square >> 320) // (order * (order - 1)))
        result += term
    return result


@lru_cache(maxsize=203)
def _grid_pair(x):
    return _series(x, True), _series(x, False)


def _combine(base, slope, sin_delta, versine):
    # Split the grid value into a binary64 head and its residual. Round the
    # correction before adding it to the head, preserving the original SVG
    # path ordering even for rotations near a shared clipping edge.
    head = base / _ONE
    correction = (base - int(head * _ONE)) / _ONE - head * versine
    residual = int(correction * _ONE) * _ONE + slope * sin_delta
    return head + residual / (_ONE * _ONE)


def rotation(degrees):
    return sincos(math.radians(degrees % 360))


def sincos(angle):
    """Return (sin, cos) with fixed rounding, independent of the host libm."""
    if abs(angle) < 2**-27:
        return angle, 1.0  # Including signed zero and subnormals.
    if not math.isfinite(angle):
        return math.nan, math.nan
    s, c = _positive(abs(angle))
    return (-s if angle < 0 else s), c


@lru_cache(maxsize=4096)
def _positive(angle):
    quadrant, x = _reduce(angle)
    if abs(x) < _ONE // 8:
        s, c = _series(x, True) / _ONE, _series(x, False) / _ONE
    else:
        # Angle addition about the nearest multiple of 1/128 radian.
        grid = round(x / _GRID) * _GRID
        a, b = _grid_pair(grid)
        delta = x - grid
        sin_delta = int((_series(delta, True) / _ONE) * _ONE)
        versine = (_ONE - _series(delta, False)) / _ONE
        s = _combine(a, b, sin_delta, versine)
        c = _combine(b, -a, sin_delta, versine)
    return ((s, c), (c, -s), (-s, -c), (-c, s))[quadrant % 4]
