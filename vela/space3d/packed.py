"""Adapt numeric buffers at the mesh and std:3d boundaries."""

from ..common.errors import VelaError
from ..vm.binary import TypedArray
from .core.geometry import invalid


_FIELDS = {
    "vertices": ("fd", 3),
    "faces": ("HI", 3),
    "edges": ("HI", 2),
    "uv": ("fd", 2),
    "groups": ("HI", 1),
}

# Let the native arity diagnostic win before looking inside any argument.
_ARITIES = {
    "bounds": (1,), "transform": (2,), "join": (1,),
    "uv": (1, 2), "raycast": (3,), "faceNormal": (2,),
}


def layout(vm, key, value, at, *, expand=True):
    """Validate the element type and charge for all numbers before boxing any."""
    kinds, width = _FIELDS[key]
    if value.kind not in kinds:
        types = "Float32Array or Float64Array" if kinds == "fd" else "Uint16Array or Uint32Array"
        raise invalid(at, f"Packed mesh {key} requires {types}")
    count, tail = divmod(len(value), width)
    if tail:
        raise invalid(at, f"Packed mesh {key} length must be a multiple of {width}")
    vm.capacity(len(value), at, len(value) if expand else 0)
    return count, width


def unpack(vm, key, value, at):
    """Produce the existing list-of-number rows without an intermediate flat list."""
    if not isinstance(value, TypedArray):
        return value
    count, width = layout(vm, key, value, at)
    if width == 1:
        return list(map(float, value.view))
    vm.charge(at, count, 96 * count)
    if not count:
        return []
    if value.kind in "fd":
        return memoryview(value.data).cast(value.kind, (count, width)).tolist()
    # Both 3D backends require VELA numbers (binary64) even for indices.
    numbers = map(float, value.view)
    return [list(row) for row in zip(*[numbers] * width)]


def _single_face(vm, source, index, at):
    """Gather just the selected polygon, even for mixed packed/list fields."""
    counts = {}
    for key in _FIELDS:
        if key not in source and key not in ("vertices", "faces"):
            continue
        field = source.get(key)
        if isinstance(field, TypedArray):
            counts[key], _ = layout(vm, key, field, at, expand=False)
        elif isinstance(field, list):
            counts[key] = len(field)
        else:
            raise VelaError(at, f"{key} must be an array", "E_TYPE")
    for key, parent in (("uv", "vertices"), ("groups", "faces")):
        if key in counts and counts[key] != counts[parent]:
            raise VelaError(at, f"{key} count must match the {parent} count", "E_TYPE")

    def checked(x, key, label):
        if type(x) is not float or not x.is_integer() or not 0 <= x < counts[key]:
            raise VelaError(at, f"{label} must be a nonnegative integer index within range", "E_TYPE")
        return int(x)

    def row(field, i):
        if isinstance(field, list):
            return field[i]
        return list(map(float, field.view[3*i:3*i+3]))

    face = row(source["faces"], checked(index, "faces", "faceIndex"))
    if not isinstance(face, list) or len(face) < 3:
        raise VelaError(at, "Each face needs at least three vertex indices", "E_TYPE")
    vm.charge(at, len(face) * 4, 384 + len(face) * 256)
    ids, points, local = {}, [], []
    for item in face:
        i = checked(item, "vertices", "faces")
        if i not in ids:
            ids[i] = float(len(points))
            points.append(row(source["vertices"], i))
        # Preserve duplicate indices for the native face validator.
        local.append(ids[i])
    return [{"vertices": points, "faces": [local]}, 0.0]


def model_args(vm, name, args, at):
    """Only replace packed fields. Never rewrite caller-owned objects or arrays."""
    if len(args) not in _ARITIES.get(name, ()):
        return args
    if name == "faceNormal":
        source = args[0]
        if isinstance(source, dict) and any(isinstance(source.get(k), TypedArray) for k in _FIELDS):
            return _single_face(vm, source, args[1], at)
        return args
    keys = ("vertices",) if name == "bounds" else _FIELDS
    # One join can instance a single buffer many times. Keep the memo local
    # to this operation so costs don't depend on earlier calls or cache hits.
    memo = {}

    def geometry(source):
        if not isinstance(source, dict):
            return source
        result = source
        for key in keys:
            value = source.get(key)
            if not isinstance(value, TypedArray):
                continue
            if result is source:
                # Native geometry reads only these fields. Avoid copying
                # unrelated application data from the caller's object.
                vm.charge(at, 1, 384)
                result = {k: source[k] for k in keys if k in source}
            if (key, value) not in memo:
                memo[key, value] = unpack(vm, key, value, at)
            result[key] = memo[key, value]
        return result

    source = first = args[0]
    if name == "join" and isinstance(source, list):
        vm.charge(at, len(source))
        for i, piece in enumerate(source):
            normalized = geometry(piece)
            if normalized is not piece:
                if first is source:
                    vm.charge(at, size=8 * len(source))
                    first = source.copy()
                first[i] = normalized
    elif name != "join":
        first = geometry(source)
    return args if first is source else [first, *args[1:]]
