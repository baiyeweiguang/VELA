"""Lazy backend for modelling, camera queries and whole-scene rendering."""

from __future__ import annotations

import importlib
import importlib.util
import os
from dataclasses import asdict
from time import perf_counter

from ..common.errors import VelaError
from .packed import model_args

MODULE = "_vela_native3d"
API_VERSION = 7
BACKENDS = ("auto", "python", "cpp")


def select_backend(value):
    requested = os.environ.get("VELA_3D_BACKEND", "auto") if value is None else value
    if requested not in BACKENDS:
        raise ValueError("backend3d must be auto, python or cpp")
    return requested


def load_backend(requested, at, *, action="Cannot load the C++ 3D backend"):
    if requested == "python":
        return None, None
    try:
        try:
            module = importlib.import_module(MODULE)
        except ModuleNotFoundError as exc:
            if exc.name != MODULE or importlib.util.find_spec(MODULE) is not None:
                raise
            if requested == "auto":
                return None, None
            raise ImportError(
                "Install the matching vela-svg-native wheel or run python -m pip install ./native"
            ) from exc
        if getattr(module, "API_VERSION", None) != API_VERSION:
            raise ImportError(
                f"{MODULE} API version mismatch. Expected version {API_VERSION}. Reinstall ./native"
            )
        info = module.build_info()
        functions = (
            "render_scene", "shadow_paths", "Curve", "MeshCache", "model", "geometry", "oval_axes", "painted_faces",
            "transform_value", "compose", "panel_uv", "panel_triangles", "panel_tiles",
            "direction", "check_camera", "mix", "orbit_camera", "assembly_links", "face_islands",
        )
        if info["backend"] != "cpp" or not all(callable(getattr(module, f, None)) for f in functions):
            raise ImportError(f"{MODULE} is missing the 3D engine")
        return module, info
    except Exception as exc:
        raise VelaError(at, f"{action}. {exc}", "E_BACKEND") from exc


def _camera(c):
    return c.eye, c.target, c.up, c.near, c.far


def _lens(lens):
    return lens.fx, lens.fy, lens.cx, lens.cy, lens.ortho


def pack(scene):
    """Source IDs are 0 for scene, 1 for camera, then 2 + original shape index."""
    paints = {}
    shapes = []
    for shape in scene.shapes:
        faces = [
            (indices, None if color is None else paints.setdefault(color, len(paints)))
            for indices, color in shape.faces
        ]
        shapes.append(
            (
                "rect" if shape.kind == "plane" else shape.kind,
                shape.vertices,
                faces,
                shape.paths,
                shape.oval,
                shape.simple_stroke,
                shape.style.get("stroke-linecap") == "round",
                any("url(" in shape.style.get(k, "") for k in ("fill", "stroke")),
            )
        )
        if shape.contours or shape.hidden_style is not None:
            shapes[-1] += (
                (shape.contours, shape.crease_angle, shape.groups,
                 shape.hidden_style is not None, shape.panel is not None),
            )
    camera, lens, orbit = scene.camera, scene.lens, scene.orbit
    motion = None
    if orbit:
        # Frame zero uses the original camera. Share time mapping with the VM.
        motion = (orbit.angle, [orbit.degrees(i) for i in range(1, orbit.samples + 1)])
    payload = {
        "camera": _camera(camera),
        "lens": _lens(lens),
        "orbit": motion,
        "viewport": scene.viewport,
        "paints": len(paints),
        "shapes": shapes,
    }
    if orbit and (orbit.timing is not None or orbit.times is not None):
        payload["timeline"] = True
    if scene.dynamic:
        tables, indices, shared = [], [], {}
        for shape in scene.shapes:
            if shape.motion is None:
                indices.append(None)
            else:
                key = id(shape.motion)
                if key not in shared:
                    shared[key] = len(tables)
                    tables.append(shape.motion)
                indices.append(shared[key])
        payload["motion"] = (
            list(map(_camera, scene.cameras)) if scene.cameras else None,
            list(map(_lens, scene.lenses)) if scene.lenses else None,
            tables,
            indices,
        )
    return payload, tuple(paints)


def native_error(scene, error):
    code, source, frame, message = error
    if source >= 2:
        shape = scene.shapes[source - 2]
        name, at, calls = shape.kind, shape.at, shape.calls
    elif source == 1:
        at, calls = scene.camera.at, scene.camera.calls
        name = "!space3d" if scene.at == at else "!camera"
    else:
        name, at, calls = "!space3d", scene.at, ()
    exc = VelaError(at, message, code)
    exc.origin = name, at
    exc.stack = calls
    exc.frame = frame
    return exc


def sample_native(module, vm, scene, timings):
    start = perf_counter() if timings else 0
    payload, paints = pack(scene)
    limits = asdict(vm.limits)
    for name in ("steps", "allocation", "string"):
        limits[name] = min(limits[name], (1 << 64) - 1)
    state = {"steps": vm.steps, "allocated": vm.allocated, "limits": limits}
    packed = perf_counter() if timings else 0
    try:
        options = {"projection_digits": vm.projection_digits}
        backend = vm.backend3d
        if (scene.orbit and backend.jobs > 1 and vm.cancel is None and vm.on_step is None
                and hasattr(module, "FramePool")):
            if backend.pool is None:
                backend.pool = module.FramePool(backend.jobs)
            options["pool"] = backend.pool
        result = module.render_scene(payload, options, state, vm.cancel)
    except MemoryError as exc:
        raise VelaError(scene.at, "3D engine ran out of memory", "E_BUDGET") from exc
    except Exception as exc:
        raise VelaError(scene.at, f"C++ 3D backend failed ({exc})", "E_BACKEND") from exc
    # Even an interrupted frame consumed part of the caller's budget.
    vm.steps += result["counters"]["steps"]
    vm.allocated += result["counters"]["allocated"]
    if "exception" in result:
        raise result["exception"]
    if "error" in result:
        error = native_error(scene, result["error"])
        if "budget" in result:
            exc = vm.exceeded(error.offset, *result["budget"])
            exc.origin, exc.stack, exc.frame = error.origin, error.stack, error.frame
            raise exc
        raise error

    from .core.refinement import Frame

    frames = []
    continuous = True
    for stable, entries in result["frames"]:
        continuous &= stable
        frame = Frame()
        for i, kind, color, value, trace in entries:
            key = i, kind, "" if color is None else paints[color]
            frame[key] = value
            if trace:
                if kind == "surface" and scene.shapes[i].receiver:
                    # A planar receiver has a single face. The order and count
                    # of temporary pieces after each clip can vary as an edge
                    # crosses a seam. Keep the actual occluding face identities.
                    # The scheduler also checks path order and midpoint error.
                    frame.sources[key] = frozenset((f, tag, src) for f, tag, src, _ in trace)
                else:
                    frame.sources[key] = list(map(tuple, trace))
        frames.append(frame)
    if timings:
        backend.parallel_frames += result.get("parallel_frames", 0)
        timings["pack"] += result["pack"] + (packed - start)
        timings["kernel"] += result["kernel"]
        timings["unpack"] += perf_counter() - packed - result["pack"] - result["kernel"]
    return [frames[i] for i in result["frame_refs"]], continuous, len(frames)


class Backend3D:
    def __init__(self, backend, profile, jobs=None):
        if jobs is not None and (type(jobs) is not int or not 1 <= jobs <= 64):
            raise ValueError("jobs must be an integer from 1 to 64")
        self.jobs = jobs or min(4, getattr(os, "process_cpu_count", os.cpu_count)() or 1)
        self.pool = None
        self.parallel_frames = 0
        self.requested = select_backend(backend)
        self.used = self.module = self.stdlib = self.build_info = None
        self.counters = {"scenes": 0, "frames": 0, "steps": 0, "allocated": 0}
        self.timings = (
            dict.fromkeys(("collect", "pack", "kernel", "unpack", "assemble"), 0.0)
            if profile
            else None
        )

    def manifest(self):
        return {
            "requested": self.requested,
            "used": self.used,
            "build_info": self.build_info,
            **({"stdlib": "cpp"} if self.stdlib is not None else {}),
            "counters": self.counters.copy(),
            **({"timings": self.timings.copy(), "parallel_frames": self.parallel_frames} if self.timings else {}),
        }

    def ensure(self, at):
        if self.used is None:
            self.module, self.build_info = load_backend(self.requested, at)
            self.used = "cpp" if self.module else "python"
        return self.module

    def require_stdlib(self, at):
        """Link std:3d once, independently of the core primitive renderer."""
        if self.stdlib is not None:
            return
        self.stdlib, self.build_info = load_backend(
            "cpp", at, action='Importing "std:3d" requires the C++ 3D engine'
        )
        if self.requested != "python":
            self.module = self.stdlib
        self.used = "cpp" if self.module else "python"

    def model(self, vm, name, args, at):
        self.counters["model_calls"] = self.counters.get("model_calls", 0) + 1
        if name == "camera.project":
            module = self.ensure(at)
            if module is None:
                from .core.camera import project

                return project(vm, args, at)
            return module.model(vm, at, name, args)
        return self.stdlib.model(vm, at, name, model_args(vm, name, args, at))

    def sample(self, vm, scene, reference, *, refinement=False):
        self.ensure(scene.at)
        steps, allocated = vm.steps, vm.allocated
        if refinement:
            self.counters.setdefault("refinement_frames", 0)
        else:
            self.counters["scenes"] += 1
        try:
            if self.module:
                frames, continuous, count = sample_native(self.module, vm, scene, self.timings)
            else:
                start = perf_counter() if self.timings else 0
                frames, continuous, count = reference(vm, scene)
                if self.timings:
                    self.timings["kernel"] += perf_counter() - start
        finally:
            self.counters["steps"] += vm.steps - steps
            self.counters["allocated"] += vm.allocated - allocated
        self.counters["refinement_frames" if refinement else "frames"] += count
        return frames, continuous
