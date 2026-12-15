"""Absolute seconds shared by visual sampling and finite sound intervals."""

import math
from decimal import Decimal
from fractions import Fraction

from .model import VelaError
from .values import decimal


def time_marks(vm, value, at, code):
    if not isinstance(value, list) or not 2 <= len(value) <= 2049:
        raise VelaError(at, "时间标记需要含 2 至 2049 项的数组", code)
    vm.capacity(len(value), at, len(value))
    previous = 0
    for i, t in enumerate(value):
        if not isinstance(t, float) or not math.isfinite(t) or t < previous:
            raise VelaError(at, f"第 {i + 1} 个时间标记需要非负、非递减的有限秒数", code)
        previous = t
    if value[0] == value[-1]:
        raise VelaError(at, "最后一个时间标记须大于首项", code)
    return tuple(value)


def visual_clock(marks):
    # As in audio.frame_at, use the decimal instants before subtracting.
    # SMIL clock values (unlike keyTimes) do not accept exponents.
    start = Fraction(str(marks[0]))
    duration = Fraction(str(marks[-1])) - start
    times = tuple(float((Fraction(str(t)) - start) / duration) for t in marks)
    begin = format(Decimal(decimal(marks[0])), "f")
    dur = format(Decimal(decimal(float(duration))), "f")
    return begin, dur, times
