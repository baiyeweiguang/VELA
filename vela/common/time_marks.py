"""Absolute seconds shared by visual sampling and finite sound intervals."""

import math

from .errors import VelaError


def time_marks(vm, value, at, code):
    if not isinstance(value, list) or not 2 <= len(value) <= 2049:
        raise VelaError(at, "Time marks must be an array of 2 to 2049 entries", code)
    vm.capacity(len(value), at, len(value))
    previous = 0
    for i, t in enumerate(value):
        if not isinstance(t, float) or not math.isfinite(t) or t < previous:
            raise VelaError(at, f"Time mark {i + 1} must be a finite nonnegative time in seconds. Times must be nondecreasing", code)
        previous = t
    if value[0] == value[-1]:
        raise VelaError(at, "The last time mark must be greater than the first", code)
    return tuple(value)
