"""Absolute seconds shared by visual sampling and finite sound intervals."""

import math

from .errors import VelaError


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
