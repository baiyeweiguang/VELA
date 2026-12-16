"""World-to-canvas queries share the scene's camera conventions and clipping planes."""

from .geometry import View, invalid, scalar, vector
from .scene import Scene


def project(vm, args, at):
    if vm.canvas is None:
        raise invalid(at, "Call camera.project inside an svg canvas")
    if len(args) not in (1, 2):
        raise invalid(at, "camera.project expects [x,y,z] and an optional orbit angle")
    vm.charge(at, 32, 768)
    point = vector(args[0], at)
    angle = scalar(args[1], at) if len(args) == 2 else 0
    scene = vm.active_scene
    if scene is None:
        if vm.last_scene is None:
            vm.last_scene = Scene(vm.camera, vm.lens, vm.canvas, at)
        scene = vm.last_scene
    index = getattr(scene, "sample_index", None)
    camera, lens = (
        scene.pose(index) if index is not None else (scene.camera, scene.lens)
    )
    view = View(camera.orbit(angle) if angle else camera, lens, scene.viewport)
    return project_point(vm, view, point, at)


def project_point(vm, view, point, at):
    """Apply the same clipping and scale conventions to live and explicit cameras."""
    camera, lens = view.camera, view.lens
    local = view.local(point)
    depth = local[2]
    if not camera.near <= depth <= camera.far:
        return None
    u, v, _ = view.project(local)
    k = 1.0 if lens.ortho else 1.0 / depth
    vm.capacity(6, at, 6)
    return [u, v, lens.fx * k, depth, lens.fy * k, view.contains(local)]
