"""Public names for the native std:3d module."""

from ...common.errors import VelaError
from ...vm.builtins import Native
from ...vm.values import UNSET

# Bump when a model operation changes its result or resource charges.
REVISION = 3

EXPORTS = {
    name: Native(f"std:3d.{name}")
    for name in (
        "box", "sphere", "cylinder", "cone", "torus", "icosahedron",
        "extrude", "lathe", "loft", "sweep", "surface",
        "bezier", "catmullRom", "transform", "join", "raycast", "faceNormal", "uv",
        "project", "bounds", "dot", "cross", "normalize",
    )
}

CURVE_METHODS = {
    name: Native(name)
    for name in ("getLength", "getPointAt", "getTangentAt", "getFrameAt", "getSpacedPoints")
}


def is_curve(vm, value):
    module = getattr(getattr(vm, "backend3d", None), "stdlib", None)
    return module is not None and isinstance(value, module.Curve)


def method(vm, value, key):
    if key in CURVE_METHODS and is_curve(vm, value):
        return CURVE_METHODS[key]
    return UNSET


def invoke(vm, name, args, receiver, at):
    if name in CURVE_METHODS:
        if not is_curve(vm, receiver):
            raise VelaError(at, f"{name} requires a 3D curve as its receiver", "E_TYPE")
        return receiver._evaluate(vm, at, name, args)
    return vm.backend3d.model(vm, name.removeprefix("std:3d."), args, at)
