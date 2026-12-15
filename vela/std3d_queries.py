"""Local mesh bounds and explicit-camera projection for std:3d."""

from .camera import project_point
from .geometry import View
from .space import Scene
from .std3d_common import arity, error, number, point


def bounds(vm, args, at):
    arity(args, at, "bounds", 1)
    shape = args[0]
    vertices = shape.get("vertices") if isinstance(shape, dict) else None
    if not isinstance(vertices, list) or not vertices:
        raise error(at, "bounds 需要含非空 vertices 点列的几何对象")
    vm.capacity(3, at, 12)
    vm.charge(at, 6 * len(vertices), 384)
    low = point(vertices[0], at)
    high = low.copy()
    for i in range(1, len(vertices)):
        for j, x in enumerate(point(vertices[i], at)):
            low[j] = min(low[j], x)
            high[j] = max(high[j], x)
    return {
        "min": low,
        "max": high,
        "center": [(a + b) / 2 for a, b in zip(low, high)],
        "size": [b - a for a, b in zip(low, high)],
    }


_INTRINSICS = {"fx", "fy", "cx", "cy"}


def project(vm, args, at):
    arity(args, at, "project", 2)
    view, position = args
    if not isinstance(view, dict):
        raise error(at, "project 的第一个参数需要相机配置对象")
    vm.charge(at, 64, 2048)
    p = point(position, at)
    camera, lens = {}, {}
    box = None
    for key, value in view.items():
        if key in ("eye", "target", "up"):
            camera[key] = point(value, at)
        elif key in ("near", "far"):
            camera[key] = number(value, at)
        elif key in _INTRINSICS:
            lens[key] = number(value, at)
        elif key == "mode":
            lens[key] = value
        elif key == "viewBox":
            if isinstance(value, str):
                vm.charge(at, len(value), 32 * len(value))
                box = value
            else:
                box = point(value, at, 4)
        else:
            raise error(at, f"project 不支持相机字段 {key[:64]}")

    # Reuse the scene's defaults and validation without inheriting or changing
    # any live camera. A calibrated camera alone has no side clipping planes.
    canvas = vm.canvas if box is None else None
    if canvas is None and box is None and not _INTRINSICS.issubset(lens):
        raise error(at, "画布外的 project 需要 viewBox 或完整的 fx、fy、cx、cy")
    scene = Scene(None, None, canvas, at, view_box=box)
    if camera:
        scene.set_values("!camera", [], camera, at)
    if lens:
        scene.set_values("!intrinsic", [], lens, at)
    return project_point(vm, View(scene.camera, scene.lens, scene.viewport), p, at)
