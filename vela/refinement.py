"""Locate visibility events between authored poses, without executing the VM again."""

from __future__ import annotations

import re
from collections import defaultdict
from copy import copy
from dataclasses import replace
from itertools import pairwise

from .model import VelaError
from .posemix import mix

_COMMAND = re.compile("[MLAZ]")


def signature(value):
    if isinstance(value, str):
        return "".join(_COMMAND.findall(value))
    return "point" if value is not None else None


def pinned_shapes(scene):
    """A decal's tiles, silhouette and rigid housing must switch together."""
    view_moves = scene.cameras or scene.lenses or scene.orbit.angle
    pinned = {
        i
        for i, s in enumerate(scene.shapes)
        if s.panel and s.panel.content and (s.motion or view_moves)
    }
    groups = {scene.shapes[i].motion_group for i in pinned} - {None}
    if groups:
        pinned.update(i for i, s in enumerate(scene.shapes) if s.motion_group in groups)
    return pinned


def batch(vm, scene, poses, reference):
    """Pack interpolated poses as one temporary motion table for either kernel."""
    # The kernel expects at least two poses per animation. A duplicate
    # endpoint is harmless, fully budgeted and not sent to the SVG writer.
    if len(poses) == 1:
        poses = poses * 2
    sub = copy(scene)
    sub.dynamic = True
    sub.orbit = replace(scene.orbit, samples=len(poses) - 1, angle=0, times=None, timing=())
    sub.cameras, sub.lenses, tables = zip(*poses)
    sub.shapes = []
    shared = {}
    for j, shape in enumerate(scene.shapes):
        if shape.motion:
            key = id(shape.motion)
            if key not in shared:
                shared[key] = tuple(row[j] for row in tables)
            shape = replace(shape, motion=shared[key])
        sub.shapes.append(shape)
    return vm.backend3d.sample(vm, sub, reference, refinement=True)[0]


def refine(vm, scene, frames, reference, steps, allocated, pinned, snapshots):
    """Probe midpoints in batches, then bisect only ambiguous time intervals.

    Return extra geometry per *channel*, indexed by the preceding authored
    sample (multiple samples may have the same time). The original clock,
    lights, constants, random stream and all user-owned values stay intact.
    """
    orbit = scene.orbit
    if not orbit or not any(shape.faces for shape in scene.shapes):
        return {}
    if not (orbit.angle or scene.cameras or scene.lenses or any(s.motion for s in scene.shapes)):
        return {}
    # Bound speculative work independently of the caller's limits, so raising
    # a limit never changes the result. Real work still pays the normal budget.
    n = orbit.samples
    probes = min(2048, 8_000_000 * n // max(1, steps), 128_000_000 * n // max(1, allocated))
    if len(pinned) == len(scene.shapes):
        return {}
    todo = [
        (i, orbit.time(i), orbit.time(i + 1), a, b)
        for i, (a, b) in enumerate(zip(frames, frames[1:]))
        if orbit.time(i) < orbit.time(i + 1)
    ]
    # Prefer a coherent pass over a prefix of a scene. At high complexity
    # keep the authored samples and let the track writer cut unsafe intervals.
    saved = defaultdict(dict)
    while todo and len(todo) <= probes:
        candidates = []
        poses = []
        for i, lo, hi, left, right in todo:
            mid = (lo + hi) * 0.5
            if not lo < mid < hi:
                continue
            f = (mid - orbit.time(i)) / (orbit.time(i + 1) - orbit.time(i))
            vm.charge(scene.at, 32 + 8 * len(scene.shapes), 768 + 384 * len(scene.shapes))
            pose = mix(scene, i, f)
            if pose is None:
                continue
            camera, lens, matrices = pose
            if orbit.angle:
                camera = camera.orbit(orbit.angle * mid)
            candidates.append((i, lo, mid, hi, left, right))
            poses.append((camera, lens, matrices))
        if not poses:
            break
        probes -= len(poses)
        try:
            tested = batch(vm, scene, poses, reference)
        except VelaError as error:
            # Kernel frame numbers are local to a batch, not source indices.
            if error.frame is not None:
                i, _, mid, *_ = candidates[min(error.frame, len(candidates) - 1)]
                error.frame = i
                error.details.update(refinement_time=mid, interval_end_frame=i + 1)
            raise
        todo = []
        for (i, lo, mid, hi, left, right), center in zip(candidates, tested):
            before = after = False
            vm.charge(
                scene.at,
                len(left) + len(center) + len(right),
                (len(left) + len(center) + len(right)) * 64,
            )
            # Preserve declaration order even for a shape seen only between keys.
            for key in dict.fromkeys((*left, *center, *right)):
                if key[0] in pinned:
                    continue
                a, b, c = left.get(key), center.get(key), right.get(key)
                if a == b == c:
                    continue
                sa, sb, sc = signature(a), signature(b), signature(c)
                # A stationary segment can start or stop being shortened
                # without changing its M/L sequence. Retain the contact too.
                stationary = not (
                    orbit.angle or scene.cameras or scene.lenses or scene.shapes[key[0]].motion
                )
                if sa == sb == sc and not (stationary and (a == b or b == c or a == c)):
                    continue
                before |= sa != sb or (stationary and a != b)
                after |= sb != sc or (stationary and b != c)
                # Keep both sides until subdivision finishes. expand() will
                # discard the probes superseded by a tighter bracket.
                series = saved[key]
                for t, data in ((lo, left), (mid, center), (hi, right)):
                    if orbit.time(i) < t < orbit.time(i + 1):
                        series[i, t] = data.get(key)
                        if scene.shapes[key[0]].motion_group is not None:
                            snapshots[i, t] = data
            if hi - lo > 1 / 2048:
                # An enter and an exit may lie inside a single coarse step.
                if before or hi - lo > 1 / 64:
                    todo.append((i, lo, mid, left, center))
                if after or hi - lo > 1 / 64:
                    todo.append((i, mid, hi, center, right))
    return saved


def boundaries(vm, at, values, events):
    """Identify the two closest samples flanking each change."""
    if not events:
        return
    vm.charge(at, len(events) * len(events).bit_length(), 160 * (len(events) + len(values)))
    iterator = iter(sorted(events.items()))
    item = next(iterator, None)
    for i, v in enumerate(values):
        nearby = []
        while item and item[0][0] == i:
            nearby.append((item[0][1], item[1]))
            item = next(iterator, None)
        if not nearby:
            continue
        previous = v
        for j, (time, pose) in enumerate(nearby):
            following = nearby[j + 1][1] if j + 1 < len(nearby) else values[i + 1]
            if (
                signature(previous) != signature(pose)
                or signature(pose) != signature(following)
                or (previous == pose) != (pose == following)
                or (previous == following and previous != pose)
            ):
                yield i, time
            previous = pose


def expanded(orbit, values, extra, selected):
    points = [(i, orbit.time(i), v) for i, v in enumerate(values)]
    points.extend((i, t, extra[i, t]) for i, t in selected)
    points.sort(key=lambda p: p[:2])
    return orbit.expanded([t for _, t, _ in points]), [v for _, _, v in points]


def expand(vm, at, orbit, values, events):
    if not events:
        return orbit, values
    return expanded(orbit, values, events, boundaries(vm, at, values, events))


def synchronized(vm, scene, frames, keys, extra, snapshots, pinned, compatible):
    """Move a painted assembly together at its silhouette cuts.

    Use the complete projected pose on either side. This also keeps parts
    with different local transforms attached to the same moving parent.
    """
    groups = defaultdict(list)
    for i, shape in enumerate(scene.shapes):
        if shape.motion_group is not None and i not in pinned:
            groups[shape.motion_group].extend(keys[i])
    tracks = {}
    for members in groups.values():
        if len(members) < 2:
            continue
        at = scene.shapes[members[0][0]].at
        clock, poses = scene.orbit, frames
        selected = set()
        for key in members:
            if key in extra:
                selected.update(boundaries(vm, at, [p.get(key) for p in frames], extra[key]))
        if selected:
            clock, poses = expanded(clock, frames, snapshots, selected)
        vm.charge(at, len(poses) * len(members), len(poses) * (96 + 16 * len(members)))
        times, shared = [clock.time(0)], [poses[0]]
        for i, (a, b) in enumerate(pairwise(poses), 1):
            time = clock.time(i)
            if time > times[-1] and any(
                not compatible(a.get(k, "M0 0"), b.get(k, "M0 0"))
                for k in members
                if k[1] != "anchor" and a.get(k) != b.get(k)
            ):
                times.append(time)
                shared.append(a)
            times.append(time)
            shared.append(b)
        if len(shared) != len(frames):
            timing = clock.expanded(times)
            tracks.update((key, (timing, shared)) for key in members)
    return tracks
