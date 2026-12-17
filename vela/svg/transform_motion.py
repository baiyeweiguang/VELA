"""Sample 2D transforms into the component animations supported by SVG SMIL."""

from __future__ import annotations

import math
from itertools import chain, islice

from ..common.errors import VelaError
from .arrays import sequence
from .checks import key_error
from .matrix import compose_transforms, matrix2d, svg_transform_list
from .model import SVG, Attribute, Element


def interpolate_tracks(tracks, i, fraction):
    """Use the same component order and linear interpolation as the emitted SMIL."""
    return compose_transforms(
        (kind, tuple((1 - fraction) * a + fraction * b for a, b in zip(values[i], values[i + 1])))
        for kind, values in tracks
    )


def _snap(x):
    """Discard a few ulps of round-off, e.g. unit scales after a rotation."""
    if math.isfinite(x) and abs(x - round(x)) <= 4 * math.ulp(x):
        return float(round(x))
    return x


def _degrees(radians):
    # Suppress libm tail differences in angles derived by decomposition.
    # Authored SVG angles and the matrix values themselves retain full precision.
    return float(format(math.degrees(radians), ".13g"))


def _angle(y, x, previous):
    """Keep rotations continuous through atan2's branch cut."""
    if not x and not y:
        return previous
    angle = _degrees(math.atan2(y, x))
    return angle + 360 * round((previous - angle) / 360)


def _two_rotations(frames):
    # A rank-one matrix with two nonzero columns cannot be R skewX scale.
    # Use R(left) scale R(right) for the whole track instead. The conformal
    # and anti-conformal parts have phases left + right and left - right.
    plus = minus = 0.0
    rows = []
    for m in frames:
        a, b, c, d, _, _ = m.affine2d()
        x, y = a / 2 + d / 2, b / 2 - c / 2
        u, v = a / 2 - d / 2, b / 2 + c / 2
        plus = _angle(y, x, plus)
        minus = _angle(v, u, minus)
        p, q = math.hypot(x, y), math.hypot(u, v)
        rows.append((((plus + minus) / 2,), (p + q, p - q), ((plus - minus) / 2,)))
    return ("rotate", "scale", "rotate"), rows


def _decompose(frames):
    """Factor the linear part by aligning the first nonzero column with its axis."""
    rows = []
    angle = delta = 0.0
    last_x = last_y = 1.0
    for m in frames:
        a, b, c, d, _, _ = m.affine2d()
        sx = math.hypot(a, b)
        if sx:
            x, y = a / sx, b / sx
            turn = _angle(b, a, angle)
            shear, sy = x * c + y * d, x * d - y * c
            if abs(shear) <= 4 * math.ulp(math.hypot(c, d)):
                shear = 0.0
        else:
            turn = _angle(-c, d, angle)
            shear, sy = 0.0, math.hypot(c, d)
        # Avoid near-90-degree skews, which lose precision on a float32 playhead.
        if abs(shear) > 100 * abs(sy):
            return _two_rotations(frames)

        # R(a) S(x,y) and R(a+180) S(-x,-y) are equivalent. Keep scale
        # signs stable through rotations, but let a reflection cross zero
        # without introducing an artificial half-turn.
        flip = last_x < 0
        reflected = (last_x < 0) != (last_y < 0)
        if not (sx and sy and last_x and last_y) or (sy < 0) != reflected:
            flip = abs(turn - angle) > 90
        if flip:
            sx, sy, shear = -sx, -sy, -shear
            turn += 180 if turn <= angle else -180
        if abs(turn - angle) == 180 and delta:
            turn = angle + math.copysign(180, delta)
        delta, angle = turn - angle, turn
        last_x, last_y = sx, sy
        skew = _degrees(math.atan(shear / sy)) if shear else 0.0
        rows.append(((angle,), (skew,), (_snap(sx), _snap(sy))))
    return ("rotate", "skewX", "scale"), rows


def _frame(value):
    if not isinstance(value, str):
        return matrix2d(value), ()
    # Never expand a long SVG string into an unbounded number of children.
    # Stream lists longer than the four factors of a matrix decomposition.
    stream = svg_transform_list(value)
    head = tuple(islice(stream, 5))
    matrix = compose_transforms(chain(head, stream))
    if len(head) > 4 or any(k == "matrix" for k, _ in head):
        return matrix, ()
    return matrix, head


def _tracks(frames, commands):
    def shape(row):
        return tuple((k, len(args)) for k, args in row)

    signature = shape(commands[0])
    if signature and all(shape(row) == signature for row in commands):
        # Identical SVG function lists preserve pivots and authored turns, even
        # when their endpoint matrices coincide (e.g. rotate(0) to rotate(360)).
        kinds = tuple(kind for kind, _ in commands[0])
        rows = [tuple(args for _, args in row) for row in commands]
    else:
        kinds, rows = _decompose(frames)
        kinds = ("translate", *kinds)
        rows = [(m.affine2d()[4:], *row) for m, row in zip(frames, rows)]
    if all(row == rows[0] for row in rows):
        return ()
    # The first animation replaces the complete base transform. Keep even
    # constant factors when they contribute to the product.
    return tuple(
        (kind, values)
        for kind, values in zip(kinds, zip(*rows))
        if any(any(x != (1 if kind == "scale" else 0) for x in args) for args in values)
    )


def sample_transform(vm, fn, at, clock, node):
    """Evaluate each callback exactly once and freeze mutable vectors immediately."""
    timing = list(clock.defaults)
    duration = next((a for a in timing if a.name == "dur"), None)
    if duration is None:
        timing.append(Attribute("dur", "8s", at))
    elif duration.value.strip() in ("media", "indefinite"):
        raise VelaError(duration.offset, "Sampling transform requires a finite dur", "E_TIMELINE")

    count = clock.samples + 1
    vm.capacity(count, at, count)
    vm.charge(at, 0, count * 1536)
    times = clock.times or tuple(i / clock.samples for i in range(count))
    if clock.times:
        timing.append(Attribute("keyTimes", vm.join(times, ";", at), at))

    frames, commands = [], []
    call = vm.bind_motion(fn, at, count, clock)
    for i, t in enumerate(times):
        try:
            with vm.sampling_at(t, i, clock):
                value = call([t, float(i)])
            if isinstance(value, str):
                vm.charge(at, len(value), 4 * len(value))
            try:
                matrix, row = _frame(value)
                frames.append(matrix)
                commands.append(row)
            except (ValueError, ArithmeticError) as exc:
                raise VelaError(at, str(exc), "E_SVG_VALUE") from exc
        except VelaError as exc:
            key_error(exc, i, count)
            exc.details.update(attribute="transform", keyframe_time=t)
            raise

    tracks = _tracks(frames, commands)
    children = []
    tag = node.name.removesuffix(node.local) + "animateTransform"
    for kind, values in tracks:
        try:
            data = sequence(vm, "values", map(list, values), count, at)
        except VelaError as exc:
            exc.details.update(attribute="transform", keyframe_time=times[exc.frame])
            raise
        attrs = [Attribute("attributeName", "transform", at), Attribute("type", kind, at)]
        if children:
            attrs.append(Attribute("additive", "sum", at))
        attrs.extend([Attribute("values", data, at), *timing])
        children.append(Element(tag, SVG, attrs, at))
    return tuple(frames), children, tracks
