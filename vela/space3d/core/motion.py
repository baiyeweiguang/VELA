"""Compile scene timelines into immutable poses shared by both projection backends."""

from __future__ import annotations

import re
from dataclasses import dataclass, replace

from ...common.errors import VelaError
from ...svg.matrix import Matrix
from ...svg.path_encoding import fmt
from ...vm.values import decimal
from .geometry import (
    IDENTITY,
    add,
    affine,
    compose,
    cross,
    invalid,
    mul,
    scalar,
    transform,
    transform_tokens,
    unit,
)


@dataclass(frozen=True)
class Orbit:
    angle: float
    duration: str
    samples: int
    repeat: str
    at: int
    timing: tuple | None = None
    preserve_cuts: bool = False
    times: tuple[float, ...] | None = None
    # Only a generated, uniform schedule with timer alignment may lose holds.
    # Explicit keys and clocks with inserted visibility events remain exact.
    aligned_uniform: bool = False

    def time(self, i):
        return self.times[i] if self.times is not None else i / self.samples

    def degrees(self, i):
        # Preserve the original operation order on uniform clocks.
        if self.times is None:
            return self.angle * i / self.samples
        return self.angle * self.times[i]

    def stamp(self, i):
        return decimal(self.times[i]) if self.times is not None else fmt(i / self.samples)

    def expanded(self, times):
        # Generated uniform schedules use the same precision as stamp().
        # Never quantize hand-authored keys, including closely spaced cuts.
        if self.times is None:
            times = [round(t, 6) for t in times]
        return replace(self, times=tuple(times), samples=len(times) - 1, aligned_uniform=False)

    def aligned(self, times):
        """Keep repeated, uniform camera cuts on the same physical tick.

        A browser can first truncate elapsed time to microseconds, then compare
        fractional progress at float precision. On a non-integral tick two
        periods can therefore choose opposite sides of the very same cut.
        Allow one timer tick and a float ulp, bounded by the sampling cadence.
        Explicit keyTimes and timeline clocks are never moved.
        """
        if self.times is not None or self.timing is not None or self.repeat != "indefinite":
            return self.expanded(times) if len(times) != self.samples + 1 else self
        ms = self.duration.endswith("ms")
        seconds = float(self.duration[:-2] if ms else self.duration[:-1]) / (1000 if ms else 1)
        guard = min(1e-6 / seconds + 2**-24, 0.0001 / self.samples) if seconds else 0
        stamps = []
        for t in times:
            tick = t * seconds * 1e6
            if not tick.is_integer() and 0 < t < 1:
                t -= guard
            stamps.append(round(t, 9))
        uniform = len(times) == self.samples + 1 and all(
            t == i / self.samples for i, t in enumerate(times)
        )
        return replace(self, samples=len(times) - 1, times=tuple(stamps), aligned_uniform=uniform)

    def attributes(self, optimized=False):
        if self.timing is not None:
            return dict(self.timing)
        attrs = {"dur": self.duration, "repeatCount": self.repeat}
        if not optimized or self.repeat != "indefinite":
            attrs["fill"] = "freeze"
        return attrs


def clock(scene, angle, attrs, at, offsets):
    """A standalone orbit keeps its historical defaults. Inside a timeline
    the generated tracks share exactly the same SMIL fields as 2D nodes.
    """
    timeline = scene.timeline
    shared = {a.name: a.value for a in timeline.defaults} if timeline else {}
    if "dur" in attrs:
        duration = attrs.pop("dur")
        pos = offsets["dur"]
        if (
            not isinstance(duration, str)
            or not (m := re.fullmatch(r"(\d+(?:\.\d*)?|\.\d+)(?:ms|s)", duration))
            or scalar(m[1], pos) <= 0
        ):
            raise invalid(pos, "!orbit dur must be a positive number with an s or ms suffix")
        shared["dur"] = duration
    shared.setdefault("dur", "8s")
    if shared["dur"] in ("indefinite", "media"):
        raise invalid(at, "3D sampling requires a finite dur")
    # A local schedule (uniform or explicit) supersedes the enclosing default.
    inherited = timeline.times if timeline and "samples" not in attrs else None
    times = attrs.pop("keyTimes", inherited)
    pos = offsets.get("samples", at)
    n = scalar(attrs.pop("samples", float(timeline.samples if timeline else 48)), pos)
    minimum = 1 if timeline else 2
    if not n.is_integer() or not minimum <= n <= 2048:
        raise invalid(pos, f"Expected an integer from {minimum} to 2048")
    if times is not None:
        n = len(times) - 1
    if "repeatCount" in attrs:
        value = attrs.pop("repeatCount")
        if value != "indefinite":
            pos = offsets["repeatCount"]
            repeat = scalar(value, pos)
            if not repeat.is_integer() or not 1 <= repeat <= 1000000:
                raise invalid(pos, "Expected an integer from 1 to 1000000")
            value = str(int(repeat))
        shared["repeatCount"] = value
    orbit = Orbit(
        angle,
        shared["dur"],
        int(n),
        shared.get("repeatCount", "indefinite"),
        at,
        tuple(shared.items()) if timeline else None,
        times=times,
    )
    if scene.dynamic and (
        scene.orbit.samples != orbit.samples
        or any(scene.orbit.time(i) != orbit.time(i) for i in range(orbit.samples + 1))
    ):
        pos = offsets.get("keyTimes", offsets.get("samples", at))
        raise invalid(pos, "The 3D sampling times are already fixed. Move !orbit before the first dynamic setting")
    return orbit


def sample_track(vm, scene, at, field, compute):
    """Sample once at the declaration, never re-execute meshes, macros or RNG setup."""
    if scene.orbit is None:
        if scene.timeline is None:
            raise VelaError(at, "Sampling a 3D function requires an enclosing !timeline or an earlier !orbit", "E_TIMELINE")
        scene.orbit = clock(scene, 0.0, {}, at, {})
    scene.dynamic = True
    n = scene.orbit.samples
    vm.capacity(n + 1, at, n + 1)
    vm.charge(at, 0, (n + 1) * 576)
    values = []
    for i in range(n + 1):
        t = scene.orbit.time(i)
        scene.sample_index = i
        try:
            values.append(compute(i, [t, float(i)]))
        except VelaError as exc:
            exc.frame = i
            exc.details.update(attribute=field, keyframe=i, keyframe_count=n + 1, keyframe_time=t)
            exc.args = (f"3D sample for {field}, frame {i + 1}/{n + 1}: {exc}",)
            raise
        finally:
            scene.sample_index = None
    return tuple(values)


def transform_value(vm, value, at):
    """Snapshot a static field or callback result before the next expression."""
    native = vm.backend3d.ensure(at)
    if isinstance(value, Matrix):
        value = value.values
    if isinstance(value, (list, tuple)):
        vm.charge(at, 16, 320)
        return native.transform_value(vm, at, value) if native else affine(value, at)
    text = vm.svg_value(value, at).value
    vm.charge(at, len(text))
    if not text:
        return IDENTITY
    if native:
        return native.transform_value(vm, at, transform_tokens(text, at))
    return transform(IDENTITY, text, at)


def transforms(vm, scene, parent, value, at):
    """Capture local and absolute poses once. Constant tracks have one entry."""
    dynamic = vm.is_callable(value)
    call = scene.bind_track(vm, value, at) if dynamic else None
    local = [] if dynamic else [value]

    def pose(i, args):
        base = parent[0] if len(parent) == 1 else parent[i]
        if call:
            local.append(transform_value(vm, call(args), at))
        if base is IDENTITY:
            return local[-1]
        # sample_track accounts for the world matrices. Each distinct
        # local pose has separate storage only when composition is needed.
        vm.charge(at, 12, 576 if dynamic or i == 0 else 0)
        native = vm.backend3d.ensure(at)
        if native:
            return native.compose(vm, at, base, local[-1])
        return compose(base, local[-1], at)

    if dynamic or len(parent) > 1:
        world = sample_track(vm, scene, at, "transform", pose)
    else:
        world = (pose(0, None),)
    return world, tuple(local)


def cofactor(matrix, n, at):
    # Cofactors preserve the orientation of reflections as well as non-uniform scale.
    x, y, z, _ = matrix
    return unit(
        add(add(mul(cross(y, z), n[0]), mul(cross(z, x), n[1])), mul(cross(x, y), n[2])), at
    )


@dataclass(frozen=True, eq=False)
class ColorTrack:
    values: tuple[str, ...]


def face_key(vm, scene, shape, n, paint):
    """A time-varying fill is one channel, not one complete path per frame color."""
    if not scene.light or (shape.motion is None and scene.lights is None):
        return paint(shape, n, scene.light)
    if shape.style.get("fill") == "none":
        return None
    key = id(shape.motion), n, shape.style.get("fill", "#000")
    if key in scene.palette:
        return scene.palette[key]
    count = scene.orbit.samples + 1
    vm.charge(shape.at, count * 4, count * 96)
    colors = []
    for i in range(count):
        try:
            normal = cofactor(shape.motion[i], n, shape.at) if shape.motion else n
            colors.append(paint(shape, normal, scene.lights[i] if scene.lights else scene.light))
        except VelaError as exc:
            exc.frame = i
            raise
    color = (
        colors[0]
        if all(v == colors[0] for v in colors)
        else scene.colors.setdefault(tuple(colors), ColorTrack(tuple(colors)))
    )
    scene.palette[key] = color
    return color
