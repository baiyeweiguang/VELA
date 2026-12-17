"""Evaluate one !space3d block into immutable world-space geometry."""

from __future__ import annotations

import math
import re
from dataclasses import dataclass, field, replace

from ...common.errors import VelaError
from ...common.rotation import sincos
from ...provenance import Drawing
from ...svg.matrix import Matrix
from ..packed import unpack
from .geometry import (
    IDENTITY,
    Camera,
    Lens,
    Vec,
    Y,
    add,
    apply,
    cross,
    dot,
    invalid,
    mul,
    normal,
    scalar,
    unit,
    vector,
)
from .motion import (
    ColorTrack,
    clock,
    face_key,
    sample_track,
    transform_value,
    transforms,
)
from .render_options import bind_options, lights, require_renderer

DEFAULT_DISTANCE = 10.0
# Fix tan(30°) at the nearest binary64 value, as in native/src/vela3d/extend/queries.cpp.
# Host libm implementations differ by one ulp for tan(radians(30)).
TAN_HALF_FOV = float.fromhex("0x1.279a74590331cp-1")
DEFAULT_NEAR, DEFAULT_FAR = 0.01, 1e9
DEFAULT_EYE = (0.0, 0.0, DEFAULT_DISTANCE)
ORIGIN = (0.0, 0.0, 0.0)
OVAL_RING = tuple(range(64))

# Establish the clock before sampling any dynamic camera, lens or light.
HEADER_GROUPS = {
    "!orbit": ("orbit", "dur", "samples", "keyTimes", "repeatCount"),
    "!camera": ("eye", "target", "up", "near", "far"),
    "!intrinsic": ("mode", "fx", "fy", "cx", "cy"),
    "!light": ("light", "ambient", "lights"),
}
HEADER_FIELDS = {key: group for group, keys in HEADER_GROUPS.items() for key in keys}

SIGNATURES = {
    "line": "x1 y1 z1 x2 y2 z2",
    "polyline": "points",
    "polygon": "points",
    "mesh": "vertices faces",
    "rect": "x y z width height",
    "plane": "x y z width height",
    "circle": "cx cy cz r",
    "ellipse": "cx cy cz rx ry",
    "point": "x y z",
    "text": "x y z",
    "g": "",
}
PAINT = {
    "fill",
    "stroke",
    "stroke-width",
    "stroke-linejoin",
    "stroke-linecap",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
    "opacity",
    "color",
    "class",
    "id",
    "vector-effect",
    "font-size",
    "font-family",
    "font-weight",
    "font-style",
    "text-anchor",
    "dominant-baseline",
    "letter-spacing",
}


def bind(name, signature, args, attrs, at, offsets, defaults=None):
    keys = signature.split()
    if len(args) > len(keys):
        if not keys:
            raise invalid(at, f"{name} does not accept positional arguments. Use named attributes")
        raise invalid(
            at, f"{name} accepts at most {len(keys)} positional arguments ({signature}), got {len(args)}"
        )
    for k, v in zip(keys, args):
        if k in attrs:
            raise VelaError(offsets[k], f"Attribute {k} conflicts with a positional argument", "E_DUP_ATTR")
        attrs[k] = v
    if defaults is not None:
        return tuple(scalar(attrs.pop(k, v), offsets.get(k, at)) for k, v in zip(keys, defaults))
    missing = [k for k in keys if k not in attrs]
    if missing:
        raise invalid(at, f"{name} is missing required fields {' '.join(missing)}")
    # Geometry backends receive positional values and one primitive offset.
    # Check named scalar coordinates while their individual locations are known.
    if name in SIGNATURES and name not in ("mesh", "polygon", "polyline"):
        for k in keys[len(args):]:
            pos = offsets[k]
            attrs[k] = scalar(attrs[k], pos)
            if attrs[k] <= 0:
                if k in ("width", "height"):
                    raise invalid(pos, "Rectangle width and height must be positive")
                if k in ("r", "rx", "ry"):
                    raise invalid(pos, "Radius must be positive")
    return [attrs.pop(k) for k in keys]


def reject(attrs, offsets):
    if attrs:
        key = next(iter(attrs))
        raise invalid(offsets[key], f"Unsupported 3D attribute {key}")


def count(value, minimum, maximum, at):
    n = scalar(value, at)
    if not n.is_integer() or not minimum <= n <= maximum:
        raise invalid(at, f"Expected an integer from {minimum} to {maximum}")
    return int(n)


@dataclass
class Shape:
    at: int
    calls: tuple
    kind: str
    style: dict
    vertices: list[Vec]
    faces: list = field(default_factory=list)
    paths: list = field(default_factory=list)
    label: str = ""
    oval: tuple[Vec, Vec, Vec] | None = None
    simple_stroke: bool = True
    motion: tuple | None = None
    panel: object | None = None
    clip_id: str | None = None
    motion_group: object | None = None
    scopes: tuple = ()

    groups: list[int] | None = None
    materials: tuple | None = None
    contours: tuple = ()
    crease_angle: float = 30.0
    hidden_style: dict | None = None
    shadow: bool = False
    receiver: bool = False
    drawing: Drawing | None = field(default=None, repr=False, compare=False)

    def samples(self, vm):
        """Materialize the fallback perimeter only if some view needs it."""
        if self.oval and not self.vertices:
            c, a, b = self.oval
            n = len(OVAL_RING)
            vm.charge(self.at, n, n * 128)
            for i in OVAL_RING:
                t = math.tau * i / n
                self.vertices.append(add(c, add(mul(a, math.cos(t)), mul(b, math.sin(t)))))
        return self.vertices


def oval_axes(values, matrix, at):
    x, y, z, rx, *tail = vector(values, at, len(values))
    ry = tail[0] if tail else rx
    if min(rx, ry) <= 0:
        raise invalid(at, "Radius must be positive")
    c = apply(matrix, (x, y, z), at)
    a, b = mul(matrix[0], rx), mul(matrix[1], ry)
    if any(abs(o) + math.hypot(u, v) > 1e24 for o, u, v in zip(c, a, b)):
        raise invalid(at, "Transformed coordinates exceed the 3D coordinate range")
    return c, a, b


def paint(shape, normal, light):
    color = shape.style.get("fill", "#000")
    if color == "none":
        return None
    if (
        color.lower() == "transparent"
        or color.startswith(("rgba(", "hsla("))
        or color.startswith("#")
        and len(color) in (5, 9)
    ):
        raise invalid(shape.at, "Occluding faces require an opaque fill")
    if light is None:
        return color
    if not re.fullmatch(r"#(?:[a-fA-F0-9]{3}|[a-fA-F0-9]{6})", color):
        raise invalid(shape.at, "Directional lighting requires a #rgb or #rrggbb fill")
    rgb = color[1:]
    if len(rgb) == 3:
        rgb = "".join(c * 2 for c in rgb)
    direction, ambient = light
    strength = ambient + (1 - ambient) * max(0.0, min(1.0, dot(normal, direction)))
    return "#" + "".join(f"{round(int(rgb[i : i + 2], 16) * strength):02x}" for i in range(0, 6, 2))


def canvas_size(value, at):
    if re.fullmatch(r"(?:\d+(?:\.\d*)?|\.\d+)(?:px)?", value):
        return scalar(value.removesuffix("px"), at)
    return None


class Scene:
    def __init__(self, camera, lens, canvas, at, timeline=None, *, view_box=None, native=None):
        self.native = native
        self.at = at
        self.camera = camera or Camera(DEFAULT_EYE, ORIGIN, Y, DEFAULT_NEAR, DEFAULT_FAR, at)
        attrs = {a.name: a.value for a in canvas.attributes} if canvas is not None else {}
        if view_box is not None:
            attrs["viewBox"] = view_box
        self.inherited_dash = attrs.get("stroke-dasharray", "none")
        self.inherited_join = attrs.get("stroke-linejoin", "round")
        self.styled = "class" in attrs or "style" in attrs
        if "viewBox" in attrs:
            x, y, width, height = self.viewport = vector(attrs["viewBox"], at, 4)
        else:
            x = y = 0.0
            width, height = (canvas_size(attrs.get(k, ""), at) for k in ("width", "height"))
            # Fallback sizes set the lens, never an artificial clipping rectangle.
            self.viewport = (x, y, width, height) if None not in (width, height) else None
            width = 300.0 if width is None else width
            height = 150.0 if height is None else height
        if min(width, height) <= 0:
            raise invalid(at, "3D canvas width and height must be positive")
        focal = height / (2 * TAN_HALF_FOV)
        self.default_lens = Lens(focal, focal, x + width / 2, y + height / 2, False)
        self.lens = lens or self.default_lens
        self.light = None
        self.sources = self.source_tracks = None
        self.orbit = None
        self.timeline = timeline
        self.dynamic = False
        self.cameras = self.lenses = self.lights = self.sample_index = None
        self.palette, self.colors = {}, {}
        self.seen = set()
        self.started = False
        self.shapes = []
        self.mesh_cache = None

    def pose(self, i):
        camera = self.cameras[i] if self.cameras else self.camera
        lens = self.lenses[i] if self.lenses else self.lens
        if i and self.orbit and self.orbit.angle:
            angle = self.orbit.degrees(i)
            camera = self.native.orbit_camera(camera, angle) if self.native else camera.orbit(angle)
        return camera, lens

    def bind_track(self, vm, fn, at, *, batch=True):
        clock = self.orbit or self.timeline
        # !orbit may replace the schedule, even with keys that compare equal.
        shared = self.timeline if self.timeline and clock.times is self.timeline.times else None
        return vm.bind_motion(fn, at, clock.samples + 1 if clock else 0, shared, batch=batch)

    def configure_header(self, vm, fields, env):
        """Evaluate the header once, then apply the usual scene declarations."""
        groups = {}
        for key, value, pos in vm.fields(fields, env):
            if key is None:
                raise invalid(pos, "!space3d accepts only named attributes and attribute spreads")
            group = HEADER_FIELDS.get(key.value)
            if group is None:
                raise key.error(f"!space3d does not support attribute {key.value}", "E_3D")
            attrs, offsets = groups.setdefault(group, ({}, {}))
            name = {"orbit": "angle", "light": "direction"}.get(key.value, key.value)
            if name == "keyTimes":
                from ...svg.motion import key_times

                value = key_times(vm, value, pos)
            attrs[name] = value
            offsets[name] = key.offset
        for group in HEADER_GROUPS:
            if group in groups:
                attrs, offsets = groups[group]
                if group == "!orbit":
                    # Timing fields alone animate the scene with a stationary eye.
                    attrs.setdefault("angle", 0.0)
                self.configure(vm, group, [], attrs, next(iter(offsets.values())), offsets)

    def configure(self, vm, name, args, attrs, at, offsets):
        if self.started:
            raise invalid(at, f"{name} must precede all 3D primitives")
        if name in self.seen:
            raise invalid(at, f"Duplicate {name} declaration in the same !space3d block")
        self.seen.add(name)
        if name == "!light" and "lights" in attrs:
            at = offsets["lights"]
            require_renderer(self, at, "lights")
            value = attrs.pop("lights")
            if attrs or args:
                raise invalid(at, "lights cannot be combined with a single directional light or ambient")
            if vm.is_callable(value):
                call = self.bind_track(vm, value, at)
                self.source_tracks = sample_track(
                    vm, self, at, "lights", lambda i, args: lights(vm, self, call(args), at)
                )
                self.sources = self.source_tracks[0]
            else:
                self.sources = lights(vm, self, value, at)
            return
        callbacks = [(v, at) for v in args if vm.is_callable(v)]
        callbacks.extend((v, offsets[k]) for k, v in attrs.items() if vm.is_callable(v))
        if callbacks and name == "!orbit":
            raise invalid(
                callbacks[0][1], "!orbit expects a fixed angle. Use a !camera function for a custom trajectory"
            )
        if not callbacks:
            self.set_values(name, args, attrs, at, offsets)
            if name == "!camera":
                self.camera = replace(self.camera, calls=tuple(vm.stack))
            return
        field = {"!camera": "camera", "!intrinsic": "lens", "!light": "light"}[name]
        # A second callback could mutate the first one's captures between frames.
        first = callbacks[0][1]
        calls = {(id(fn), pos): self.bind_track(vm, fn, pos, batch=len(callbacks) == 1)
                 for fn, pos in callbacks}

        # A callback may reuse one array for all samples. Snapshot its return
        # before evaluating the next field or advancing the clock.
        def pose(i, params):
            def get(v, pos):
                if vm.is_callable(v):
                    v = calls[id(v), pos](params)
                if isinstance(v, list):
                    if len(v) not in (3, 6):
                        raise invalid(pos, "3D sampling accepts only three-component vectors or six-component camera values")
                    v = tuple(v)
                return v

            a = [get(v, at) for v in args]
            fields = {k: get(v, offsets[k]) for k, v in attrs.items()}
            original = getattr(self, field)
            try:
                self.set_values(name, a, fields, at, offsets)
                value = getattr(self, field)
            finally:
                setattr(self, field, original)
            return replace(value, calls=tuple(vm.stack)) if name == "!camera" else value

        poses = sample_track(vm, self, first, name, pose)
        setattr(self, field, poses[0])
        setattr(self, {"camera": "cameras", "lens": "lenses", "light": "lights"}[field], poses)

    def set_values(self, name, args, attrs, at, offsets):
        # For a conflict between fields, point at the later winning definition.
        def latest(*keys):
            return max((offsets[k] for k in keys if k in offsets), default=at)

        def direction(p, pos):
            return self.native.direction(pos, p) if self.native else unit(p, pos)

        def expand(key, keys):
            if key in attrs:
                data = vector(attrs.pop(key), offsets[key])
                for k, v in zip(keys, data):
                    if k in attrs:
                        raise VelaError(latest(key, k), f"Attribute {key} duplicates {k}", "E_DUP_ATTR")
                    attrs[k] = v
                    offsets[k] = offsets[key]

        if name == "!camera":
            if len(args) == 1 and isinstance(args[0], (list, tuple)):
                args = list(vector(args[0], at, 6 if len(args[0]) == 6 else 3))
            expand("eye", ("ex", "ey", "ez"))
            expand("target", ("tx", "ty", "tz"))
            values = bind(name, "ex ey ez tx ty tz", args, attrs, at, offsets, DEFAULT_EYE + ORIGIN)
            eye, target = values[:3], values[3:]
            up_at = offsets.get("up", at)
            up = direction(vector(attrs.pop("up", Y), up_at), up_at)
            near = scalar(attrs.pop("near", DEFAULT_NEAR), offsets.get("near", at))
            far = scalar(attrs.pop("far", DEFAULT_FAR), offsets.get("far", at))
            if not 1e-15 <= near < far:
                pos = offsets.get("near", at) if near < 1e-15 else latest("near", "far")
                raise invalid(pos, "Expected 1e-15 <= near < far")
            self.camera = Camera(eye, target, up, near, far, at)
            try:
                if self.native:
                    self.native.check_camera(at, eye, target, up)
                else:
                    self.camera.basis()
            except VelaError as exc:
                keys = ("ex", "ey", "ez", "tx", "ty", "tz")
                exc.offset = latest(*keys) if eye == target else latest(*keys, "up")
                raise
        elif name == "!intrinsic":
            if args and args[0] in ("ortho", "perspective"):
                if "mode" in attrs:
                    raise VelaError(offsets["mode"], "Attribute mode conflicts with a positional argument", "E_DUP_ATTR")
                mode = args.pop(0)
            else:
                mode = attrs.pop("mode", "perspective")
            if mode not in ("ortho", "perspective"):
                raise invalid(offsets.get("mode", at), "!intrinsic mode must be ortho or perspective")
            default = self.default_lens
            f = default.fx / DEFAULT_DISTANCE if mode == "ortho" else default.fx
            fx, fy, cx, cy = bind(
                name, "fx fy cx cy", args, attrs, at, offsets, (f, f, default.cx, default.cy)
            )
            if min(fx, fy) <= 0:
                pos = offsets.get("fx" if fx <= 0 else "fy", at)
                raise invalid(pos, "Focal lengths or orthographic scale factors must be positive")
            self.lens = Lens(fx, fy, cx, cy, mode == "ortho")
        elif name == "!light":
            if len(args) == 1 and isinstance(args[0], (list, tuple)):
                args = list(vector(args[0], at))
            expand("direction", ("x", "y", "z"))
            xyz = bind(name, "x y z", args, attrs, at, offsets)
            axis = tuple(scalar(v, offsets.get(k, at)) for k, v in zip("xyz", xyz))
            axis = direction(axis, latest("x", "y", "z"))
            ambient = scalar(attrs.pop("ambient", 0.25), offsets.get("ambient", at))
            if not 0 <= ambient <= 1:
                raise invalid(offsets["ambient"], "ambient must be between 0 and 1")
            self.light = (axis, ambient)
        elif name == "!orbit":
            angle = (
                scalar(bind(name, "angle", args, attrs, at, offsets)[0], offsets.get("angle", at))
                if args or "angle" in attrs
                else 360.0
            )
            self.orbit = clock(self, angle, attrs, at, offsets)
        reject(attrs, offsets)


def points(value, vm, at):
    if isinstance(value, str):
        vm.charge(at, len(value), len(value) * 32)
        value = re.split(r"[\s,]+", value.strip())
    if not isinstance(value, list) or not value:
        raise invalid(at, "Expected a nonempty sequence of XYZ points")
    vm.charge(at, len(value), len(value) * 112)
    if not isinstance(value[0], list):
        if len(value) % 3:
            raise invalid(at, "XYZ coordinate count must be a multiple of 3")
        value = [value[i : i + 3] for i in range(0, len(value), 3)]
    return [vector(p, at) for p in value]


def geometry(kind, values, attrs, vm, at):
    """Return vertices, convex face index lists, and original line strips."""
    if kind in ("text", "point"):
        return [vector(values, at)], [], []
    if kind == "line":
        return [vector(values[:3], at), vector(values[3:], at)], [], [(0, 1)]
    if kind == "mesh":
        vertices = points(values[0], vm, at)
        rows = values[1]
        if not isinstance(rows, list) or not rows:
            raise invalid(at, "mesh faces must be a nonempty array of vertex index lists")
        faces = []
        edges = {}
        for row in rows:
            if not isinstance(row, list) or len(row) < 3:
                raise invalid(at, "Each mesh face needs at least three vertex indices")
            vm.charge(at, len(row), len(row) * 224)
            face = tuple(count(v, 0, len(vertices) - 1, at) for v in row)
            if len(set(face)) != len(face):
                raise invalid(at, "A mesh face cannot repeat a vertex index")
            faces.append(face)
            for i, j in zip(face, face[1:] + face[:1]):
                edges.setdefault((min(i, j), max(i, j)), (i, j))
        if "edges" in attrs:
            # Generated geometry can triangulate a face for visibility while
            # keeping only the model's original edges for stroking.
            selected = attrs.pop("edges")
            if not isinstance(selected, list):
                raise invalid(at, "mesh edges must be an array of index pairs")
            vm.charge(at, 2 * len(selected), 160 * len(selected))
            visible = {}
            for edge in selected:
                if not isinstance(edge, list) or len(edge) != 2:
                    raise invalid(at, "Each mesh edge needs two vertex indices")
                i, j = (count(v, 0, len(vertices) - 1, at) for v in edge)
                key = min(i, j), max(i, j)
                if key not in edges:
                    raise invalid(at, "Each mesh edge must belong to a face in faces")
                visible.setdefault(key, (i, j))
            edges = visible
        return vertices, faces, list(edges.values())
    if kind in ("polygon", "polyline"):
        vertices = points(values[0], vm, at)
        if kind == "polyline":
            if len(vertices) < 2:
                raise invalid(at, "A polyline needs at least two vertices")
            return vertices, [], [tuple(range(len(vertices)))]
        vertices = [v for i, v in enumerate(vertices) if not i or v != vertices[i - 1]]
        if vertices[-1] == vertices[0]:
            vertices.pop()
        if len(vertices) < 3:
            raise invalid(at, "A face needs at least three vertices")
    elif kind in ("rect", "plane"):
        x, y, z, w, h = vector(values, at, 5)
        if min(w, h) <= 0:
            raise invalid(at, "Rectangle width and height must be positive")
        vertices = [(x, y, z), (x + w, y, z), (x + w, y + h, z), (x, y + h, z)]
    else:
        x, y, z, rx, *tail = vector(values, at, len(values))
        ry = tail[0] if tail else rx
        if min(rx, ry) <= 0:
            raise invalid(at, "Radius must be positive")
        n = count(attrs.pop("segments"), 3, 4096, at)
        vm.charge(at, n, n * 128)
        vertices = []
        for i in range(n):
            s, c = sincos(math.tau * i / n)
            vertices.append((x + rx * c, y + ry * s, z))
    ring = tuple(range(len(vertices)))
    return vertices, [ring], [ring + (0,)]


@dataclass
class SpaceContext:
    scene: Scene
    world: tuple = (IDENTITY,)
    local: tuple = (IDENTITY,)
    style: dict = field(default_factory=dict)
    text: list | None = None
    group: bool = False
    motion_group: object | None = None
    scopes: tuple = ()

    def current_matrix(self, local: bool) -> Matrix:
        poses = self.local if local else self.world
        i = self.scene.sample_index
        x, y, z, p = poses[i if i is not None and len(poses) > 1 else 0]
        return Matrix((*x, 0.0, *y, 0.0, *z, 0.0, *p, 1.0))

    def execute(self, vm, children, env, sink):
        previous = vm.spatial_context
        vm.spatial_context = self
        try:
            vm.execute(children, env, replace(sink, space=self))
        finally:
            vm.spatial_context = previous

    def emit(self, vm, stmt, env, sink):
        at = stmt.at
        if self.text is not None:
            if stmt.kind != "literal" or stmt.args[0] != "text":
                raise invalid(at, "3D text accepts only !text and computation statements")
            self.text.append(vm.svg_value(vm.eval(stmt.args[2], env), at).value)
            return
        if stmt.kind not in ("element", "setting"):
            raise invalid(at, "!space3d accepts only 3D primitives. Nested spaces and direct text output are unsupported")
        tag, fields, *rest = stmt.args
        kind = tag.value

        def capture_style(name, value, pos):
            # Check ordinary SVG insertions even if a later field replaces them.
            if name in PAINT and not (name == "stroke-dasharray" and isinstance(value, list)):
                return vm.svg_value(value, pos).value
            return value

        args, attrs = [], {}
        offsets = {}
        drawing = Drawing(sink.trace) if kind in SIGNATURES else None
        for key, value, pos in vm.fields(
            fields, env, capture=capture_style if drawing else None,
            drawing=drawing, signature=SIGNATURES[kind].split() if drawing else (),
        ):
            if key is None:
                args.append(value)
            else:
                if kind == "!orbit" and key.value == "keyTimes":
                    from ...svg.motion import key_times

                    value = key_times(vm, value, pos)
                elif key.value == "transform" and kind in SIGNATURES and not vm.is_callable(value):
                    value = transform_value(vm, value, pos)
                elif key.value == "stroke-dasharray" and isinstance(value, list):
                    from ...svg.arrays import array_value

                    value = vm.svg_value(array_value(vm, kind, key.value, value, pos), pos).value
                attrs[key.value] = value
                offsets[key.value] = key.offset
        if stmt.kind == "setting":
            if self.group:
                raise invalid(at, f"{kind} cannot appear inside a 3D g")
            self.scene.configure(vm, kind, args, attrs, at, offsets)
            return
        if kind not in SIGNATURES:
            raise invalid(at, f"Unsupported 3D primitive {kind}")
        self.scene.started = True
        vm.charge(at, size=384)
        values = bind(kind, SIGNATURES[kind], args, attrs, at, offsets)
        world, local = self.world, (IDENTITY,)
        if "transform" in attrs:
            world, local = transforms(vm, self.scene, world, attrs.pop("transform"), offsets["transform"])
        motion = world if len(world) > 1 else None
        style = self.style.copy()
        for k in list(attrs):
            if k in PAINT:
                style[k] = attrs.pop(k)
        children = rest[0]
        if kind == "g":
            reject(attrs, offsets)
            if children is None or "id" in style:
                raise invalid(at, "A 3D g requires a child block. Place id on an individual primitive")
            # Use one identity for all parts of the outermost moving group.
            group = self.motion_group or (object() if motion else None)
            scope = SpaceContext(
                self.scene, world, local, style, group=True, motion_group=group,
                scopes=self.scopes + (object(),),
            )
            scope.execute(vm, children, env, sink)
            return
        textured = kind == "mesh" and ("uv" in attrs or children is not None)
        if children is not None and kind not in ("text", "plane", "mesh"):
            raise invalid(at, f"3D {kind} does not accept children")
        mode = attrs.pop("mode", "solid") if kind == "mesh" else "solid"
        if mode not in ("solid", "wireframe", "hidden"):
            raise invalid(offsets["mode"], "mesh mode must be solid, hidden or wireframe")
        if textured and (mode != "solid" or "uv" not in attrs or children is None):
            raise invalid(at, "A mesh texture requires mode=solid, uv and a 2D SVG child block")
        if kind == "mesh":
            for i, key in enumerate(("vertices", "faces")):
                values[i] = unpack(vm, key, values[i], offsets.get(key, at))
            for key in ("edges", "uv"):
                if key in attrs:
                    attrs[key] = unpack(vm, key, attrs[key], offsets[key])
        shape = Shape(
            at, tuple(vm.stack), kind, style, [], motion=motion, motion_group=self.motion_group,
            scopes=self.scopes, drawing=drawing,
        )
        # Animated geometry stays in local coordinates. Apply absolute poses,
        # never compound the previous sample's transform.
        matrix = IDENTITY if motion else world[0]
        if kind == "plane":
            from .panels import collect

            shape.panel = collect(vm, sink, env, children, values, style, attrs, at)
        shape.simple_stroke = (
            not self.scene.styled
            and "class" not in style
            and style.get("stroke-dasharray", self.scene.inherited_dash) == "none"
        )
        if (
            kind == "mesh"
            and style.get("stroke-linecap") == "round"
            and style.get("stroke-linejoin", self.scene.inherited_join) != "round"
        ):
            shape.simple_stroke = False
        native = self.scene.native
        geometry_at = offsets.get("points", at) if kind in ("polygon", "polyline") else at
        if kind in ("circle", "ellipse") and "segments" in attrs:
            count(attrs["segments"], 3, 4096, offsets["segments"])
        if kind in ("circle", "ellipse") and "segments" not in attrs:
            shape.oval = native.oval_axes(vm, at, values, matrix) if native else oval_axes(values, matrix, at)
            faces, paths = [OVAL_RING], [OVAL_RING + (0,)]
        elif native:
            if kind == "mesh" and vm.cancel is None:
                if self.scene.mesh_cache is None:
                    self.scene.mesh_cache = native.MeshCache()
                vertices, faces, paths = self.scene.mesh_cache.collect(vm, at, values, attrs, matrix)
            else:
                vertices, faces, paths = native.geometry(vm, geometry_at, kind, values, attrs, matrix)
            shape.vertices = vertices
        else:
            vertices, faces, paths = geometry(kind, values, attrs, vm, geometry_at)
            vm.charge(at, len(vertices), len(vertices) * 112)
            shape.vertices = [apply(matrix, v, geometry_at) for v in vertices]
        bind_options(vm, self.scene, shape, attrs, faces, textured, mode)
        if textured:
            from .panels import collect, triangles

            shape.panel = collect(vm, sink, env, children, values, style, attrs, at, len(vertices))
            faces = triangles(vm, faces, shape.panel.uv, at)
        if kind == "point":
            pos = offsets.get("r", at)
            radius = scalar(attrs.pop("r", 2.0), pos)
            if radius <= 0:
                raise invalid(pos, "The r attribute of point must be positive")
            style["r"] = vm.svg_value(radius, pos).value
        if kind == "text":
            parts = []
            if children is not None:
                scope = SpaceContext(self.scene, world, local, style, text=parts)
                scope.execute(vm, children, env, sink)
            shape.label = vm.join(parts, "", at)
        if "clipId" in attrs:
            pos = offsets["clipId"]
            if not faces or mode != "solid" or style.get("fill") == "none":
                raise invalid(pos, "clipId requires a filled 3D primitive")
            name = vm.svg_value(attrs.pop("clipId"), pos).value
            if not name or name.startswith("#") or any(c.isspace() for c in name):
                raise invalid(pos, "clipId must be a nonempty ID without whitespace or a leading #")
            shape.clip_id = name
        reject(attrs, offsets)
        if mode != "solid":
            style["fill"] = "none"
        if kind in ("line", "polyline") or kind == "mesh" and style.get("fill") == "none":
            style.setdefault("stroke", "currentColor")
        if style.get("stroke", "none") != "none" or shape.hidden_style is not None:
            shape.paths = paths
        if faces and mode != "wireframe" and (kind == "mesh" or style.get("fill") != "none"):
            if "opacity" in style and scalar(style["opacity"], at) != 1:
                raise invalid(at, "3D occluding faces must be opaque")
            if native:
                shape.faces = native.painted_faces(vm, at, self.scene, shape, faces)
            else:
                collect_faces(vm, self.scene, shape, faces, textured)
        self.scene.shapes.append(shape)


def collect_faces(vm, scene, shape, faces, textured):
    """Reference path. Consume UV triangles in order so budget errors keep their source."""
    at = shape.at
    tracks = {}
    for indices in faces:
        if shape.oval:
            n = unit(cross(*shape.oval[1:]), at)
        else:
            vm.charge(at, len(indices), 128)
            n = normal([shape.vertices[i] for i in indices], at)
        color = face_key(vm, scene, shape, n, paint)
        if textured:
            # Visibility merges equal paints. Distinct UV triangles need
            # their own clip even when all faces have the same colour.
            if isinstance(color, ColorTrack):
                color = ColorTrack(color.values)
            else:
                if color not in tracks:
                    count = scene.orbit.samples + 1 if scene.orbit else 1
                    vm.charge(at, count, count * 8)
                    tracks[color] = (color,) * count
                color = ColorTrack(tracks[color])
        shape.faces.append((indices, color))
