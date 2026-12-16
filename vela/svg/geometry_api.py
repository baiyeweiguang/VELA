"""Geometry values shared by both computation engines and SVG serialization."""

from __future__ import annotations

from bisect import bisect_right
from dataclasses import dataclass

from ..common.errors import VelaError
from .matrix import Matrix, MatrixError, parse_svg_transform
from .model import SVG, Element
from .transform_motion import interpolate_tracks

MATRIX_METHODS = {"T", "inverse"}
PATH_METHODS = {"getTotalLength", "getPointAtLength"}
QUERIES = {"getLocalMatrix", "getCTM"}


def matrix_value(vm, args, at):
    if len(args) != 1 or not isinstance(args[0], list):
        raise VelaError(at, "matrix expects one array argument", "E_TYPE")
    vm.charge(at, 16, 768)
    try:
        return Matrix.from_array(args[0])
    except MatrixError as exc:
        raise VelaError(at, str(exc), "E_TYPE") from None


def matrix_method(vm, m, name, args, at):
    if args:
        raise VelaError(at, f"{name} takes no arguments", "E_TYPE")
    vm.charge(at, 128 if name == "inverse" else 16, 768)
    try:
        return m.transpose() if name == "T" else m.inverse()
    except MatrixError as exc:
        raise VelaError(at, str(exc), "E_TYPE") from None


def path_method(vm, path, name, args, at):
    if name == "getTotalLength":
        if args:
            raise VelaError(at, "getTotalLength takes no arguments", "E_TYPE")
        return path.getTotalLength()
    if len(args) != 1:
        raise VelaError(at, "getPointAtLength expects one distance", "E_TYPE")
    vm.charge(at, 32, 256)
    vm.capacity(2, at, 2)
    return path.getPointAtLength(args[0], at)


def matrix_product(vm, left, right, at):
    if not isinstance(left, Matrix):
        raise VelaError(at, "Matrix multiplication requires a matrix on the left", "E_TYPE")
    if isinstance(right, list):
        vm.charge(at, 16, 256)
        vm.capacity(len(right), at, len(right))
    else:
        vm.charge(at, 64, 768)
    try:
        return left * right
    except MatrixError as exc:
        raise VelaError(at, str(exc), "E_TYPE") from None


@dataclass
class TransformContext:
    """An enclosing SVG element. Parse literal transforms only on demand."""

    parent: TransformContext | None
    node: Element
    motion: tuple | None
    static: Matrix | None = None

    def matrix(self, vm, at):
        if self.motion is None:
            if self.static is None:
                attr = (
                    next((a for a in self.node.attributes if a.name == "transform"), None)
                    if self.node.namespace == SVG
                    else None
                )
                if attr is None:
                    self.static = Matrix()
                else:
                    vm.charge(at, len(attr.value), 768)
                    try:
                        self.static = parse_svg_transform(attr.value)
                    except (ValueError, ArithmeticError) as exc:
                        raise VelaError(attr.offset, str(exc), "E_SVG_VALUE") from None
            return self.static

        clock, frames, tracks = self.motion
        if vm.sample is None or not tracks:
            return frames[0]
        t, index, caller = vm.sample
        if caller is clock:
            return frames[index]
        # For independently keyed nested callbacks use the same normalized time
        # and the same per-component interpolation as the emitted SMIL tracks.
        if clock.times:
            i = bisect_right(clock.times, t) - 1
            if i == len(frames) - 1 or clock.times[i] == t:
                return frames[i]
            fraction = (t - clock.times[i]) / (clock.times[i + 1] - clock.times[i])
        else:
            pos = t * clock.samples
            i = int(pos)
            fraction = pos - i
            if not fraction:
                return frames[i]
        vm.charge(at, 16 * len(tracks), 768)
        return interpolate_tracks(tracks, i, fraction)


def current_matrix(vm, local, args, at):
    if args:
        raise VelaError(at, "Current transform queries take no arguments", "E_TYPE")
    if vm.canvas is None:
        raise VelaError(at, "Query the current transform inside an svg canvas", "E_TYPE")
    vm.charge(at, 16, 768)
    try:
        if vm.spatial_context is not None:
            return vm.spatial_context.current_matrix(local)
        ctx = vm.transform_context
        result = Matrix()
        while ctx is not None:
            vm.charge(at, 16, 768)
            result = ctx.matrix(vm, at) * result
            if local:
                break
            ctx = ctx.parent
        return result
    except VelaError:
        raise
    except (ValueError, ArithmeticError) as exc:
        raise VelaError(at, str(exc), "E_SVG_VALUE") from None
