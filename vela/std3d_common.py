"""Input and allocation contracts shared by std:3d geometry builders."""

from __future__ import annotations

import math

from .model import VelaError


def error(at, message):
    return VelaError(at, message, "E_TYPE")


def arity(args, at, name, lo, hi=None):
    if hi is None:
        hi = lo
    if not lo <= len(args) <= hi:
        expected = str(lo) if lo == hi else f"{lo} 至 {hi}"
        raise error(at, f"{name} 需要 {expected} 个参数，实际收到 {len(args)} 个")


def number(value, at):
    if type(value) is not float or not abs(value) <= 1e24:
        raise error(at, "三维参数需要绝对值不超过 1e24 的有限数值")
    return value


def point(p, at, dim=3):
    if not isinstance(p, list) or len(p) != dim:
        raise error(at, f"需要 {dim} 个坐标分量的数组")
    return [number(v, at) for v in p]


def positive(value, at):
    if number(value, at) <= 0:
        raise error(at, "长度或半径必须为正数")
    return value


def segments(value, at, minimum=3):
    if not number(value, at).is_integer() or not minimum <= value <= 4096:
        raise error(at, f"分段数需要 {minimum} 到 4096 之间的整数")
    return int(value)


def unit(a, at):
    scale = max(map(abs, a))
    if not scale or not math.isfinite(scale):
        raise error(at, "零向量或非有限向量无法归一化")
    # Scale first to retain the direction of subnormal vectors.
    scaled = [v / scale for v in a]
    length = math.hypot(*scaled)
    return [v / length for v in scaled]


def reserve(vm, at, nvertices, nfaces):
    # Include the inner arrays, coordinates and indices in the estimate.
    # Check both output lengths before allocating either of the two buffers.
    vm.capacity(max(nvertices, nfaces, 3), at, 0)
    vm.charge(at, 8 * nvertices + 6 * nfaces, 224 * nvertices + 256 * nfaces)
