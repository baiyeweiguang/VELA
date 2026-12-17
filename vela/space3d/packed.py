"""Adapt numeric buffers for mesh input."""

from ..vm.binary import TypedArray
from .core.geometry import invalid


_FIELDS = {
    "vertices": ("fd", 3),
    "faces": ("HI", 3),
    "edges": ("HI", 2),
    "uv": ("fd", 2),
    "groups": ("HI", 1),
}


def layout(vm, key, value, at):
    """Validate the element type and charge for all numbers before boxing any."""
    kinds, width = _FIELDS[key]
    if value.kind not in kinds:
        types = "Float32Array or Float64Array" if kinds == "fd" else "Uint16Array or Uint32Array"
        raise invalid(at, f"Packed mesh {key} requires {types}")
    count, tail = divmod(len(value), width)
    if tail:
        raise invalid(at, f"Packed mesh {key} length must be a multiple of {width}")
    vm.capacity(len(value), at, len(value))
    return count, width


def unpack(vm, key, value, at):
    """Produce the existing list-of-number rows without an intermediate flat list."""
    if not isinstance(value, TypedArray):
        return value
    count, width = layout(vm, key, value, at)
    vm.charge(at, count, 96 * count)
    if not count:
        return []
    if value.kind in "fd":
        return memoryview(value.data).cast(value.kind, (count, width)).tolist()
    # Both 3D backends require VELA numbers (binary64) even for indices.
    numbers = map(float, value.view)
    return [list(row) for row in zip(*[numbers] * width)]
