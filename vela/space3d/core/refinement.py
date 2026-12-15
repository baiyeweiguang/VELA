"""Locate visibility events between authored poses, without executing the VM again."""

from __future__ import annotations

import math
import re
from collections import defaultdict
from copy import copy
from dataclasses import replace
from itertools import pairwise

from ...common.errors import VelaError
from .assemblies import Island
from .posemix import mix

_COMMAND = re.compile("[MLAZ]")


class Frame(dict):
    """Per-channel projected data and the input primitives surviving clipping.

    Surface records are (face, -1, vertex count, piece count) or
    (face, -2, occluder, piece count). Stroke records are (i, j, start, end)
    with -1 for original endpoints, -2 for the frustum, else a face ID.
    """

    def __init__(self):
        super().__init__()
        self.sources = {}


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
    sub.orbit = replace(
        scene.orbit, samples=len(poses) - 1, angle=0, times=None, timing=()
    )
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


def refine(vm, scene, frames, reference, steps, allocated, pinned, plan):
    """Probe midpoints in batches, then bisect only ambiguous time intervals.

    Return extra geometry per *channel*, indexed by the preceding authored
    sample (multiple samples may have the same time). The original clock,
    lights, constants, random stream and all user-owned values stay intact.
    """
    orbit = scene.orbit
    if not orbit or not (plan.linked or any(shape.faces for shape in scene.shapes)):
        return {}
    if not (
        orbit.angle
        or scene.cameras
        or scene.lenses
        or any(s.motion for s in scene.shapes)
    ):
        return {}
    plan.watch(frames, pinned)
    # Bound speculative work independently of the caller's limits, so raising
    # a limit never changes the result. Real work still pays the normal budget.
    n = orbit.samples
    probes = min(
        2048, 8_000_000 * n // max(1, steps), 128_000_000 * n // max(1, allocated)
    )
    if len(pinned) == len(scene.shapes):
        return {}
    todo = [
        (i, orbit.time(i), orbit.time(i + 1), a, b)
        for i, (a, b) in enumerate(pairwise(frames))
        if orbit.time(i) < orbit.time(i + 1)
    ]
    if todo and len(todo) <= probes:
        # The last frame may alias frame zero on a closed orbit. Align an
        # independent dictionary so its incoming path cannot change the start.
        if frames[0] is frames[-1] and todo[-1][0] == n - 1:
            frames[-1] = copy(frames[0])
            todo[-1] = (*todo[-1][:-1], frames[-1])
        for a, b in pairwise(frames):
            plan.align(vm, scene, a, b)
    # Prefer a coherent pass over a prefix of a scene. At high complexity
    # keep the authored samples and let the track writer cut unsafe intervals.
    saved = defaultdict(dict)
    native = vm.backend3d.ensure(scene.at)
    while todo and len(todo) <= probes:
        candidates = []
        poses = []
        for i, lo, hi, left, right in todo:
            mid = (lo + hi) * 0.5
            if not lo < mid < hi:
                continue
            f = (mid - orbit.time(i)) / (orbit.time(i + 1) - orbit.time(i))
            vm.charge(
                scene.at, 32 + 8 * len(scene.shapes), 768 + 384 * len(scene.shapes)
            )
            degrees = orbit.angle * mid
            pose = native.mix(scene, i, f, degrees) if native else mix(scene, i, f)
            if pose is None:
                continue
            if not native and degrees:
                camera, lens, matrices = pose
                pose = camera.orbit(degrees), lens, matrices
            candidates.append((i, lo, mid, hi, left, right))
            poses.append(pose)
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
            plan.align(vm, scene, left, center, right)
            keys = dict.fromkeys((*left, *center, *right))
            failed = plan.check(vm, scene, (i, lo, hi), left, center, right, keys)
            for key in keys:
                if key[0] in pinned or plan.owner(key) is not None:
                    continue
                a, b, c = left.get(key), center.get(key), right.get(key)
                if a == b == c:
                    continue
                sa, sb, sc = signature(a), signature(b), signature(c)
                # A stationary segment can start or stop being shortened
                # without changing its M/L sequence. Retain the contact too.
                stationary = not (
                    orbit.angle
                    or scene.cameras
                    or scene.lenses
                    or scene.shapes[key[0]].motion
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
            if hi - lo > 1 / 2048:
                # An enter and an exit may lie inside a single coarse step.
                if before or failed or hi - lo > 1 / 64:
                    todo.append((i, lo, mid, left, center))
                if after or failed or hi - lo > 1 / 64:
                    todo.append((i, mid, hi, center, right))
    return saved


def boundaries(vm, at, values, events):
    """Identify the two closest samples flanking each change."""
    if not events:
        return
    vm.charge(
        at, len(events) * len(events).bit_length(), 160 * (len(events) + len(values))
    )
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


_NUMBER = re.compile(r"-?[0-9.]+")
_ARC = re.compile(r"A[0-9.]+ [0-9.]+ [-0-9.]+ [01] [01] ")
_TOLERANCE = 0.25


def _interpolates(vm, at, a, m, b, compatible, fraction=0.5):
    """Test a projected sample against the path the browser draws."""
    if a is None or m is None or b is None:
        return a == m == b
    if a == m == b:
        return True
    limit = min(_TOLERANCE, vm.visual_error or _TOLERANCE)
    if isinstance(a, tuple):
        coords = a, m, b
    else:
        vm.charge(at, 1 + (len(a) + len(m) + len(b)) // 8)
        if not (compatible(a, m) and compatible(m, b) and compatible(a, b)):
            return False
        if "A" in a:
            # Stable radii, axes and flags let a group translate a conic
            # without mistaking its arc parameters for screen coordinates.
            if not (_ARC.findall(a) == _ARC.findall(m) == _ARC.findall(b)):
                return False
            coords = (_NUMBER.findall(_ARC.sub(" ", d)) for d in (a, m, b))
        else:
            coords = (_NUMBER.findall(d) for d in (a, m, b))
    diff = (
        float(x) * (1 - fraction) + float(z) * fraction - float(y)
        for x, y, z in zip(*coords)
    )
    return all(math.hypot(x, y) <= limit for x, y in zip(diff, diff))


class Schedule:
    """A shared subdivision tree with a different stopping depth per assembly."""

    def __init__(self, linked, compatible):
        self.linked = linked
        self.compatible = compatible
        self.probed = {}
        self.parents = {}
        self.failed = defaultdict(dict)
        self.seen = {}
        self.individual = set()

    def owner(self, key):
        if isinstance(key[2], Island) or key in self.individual:
            return key
        return self.linked.get(key[0])

    def watch(self, frames, pinned):
        # A lone clipped line can keep exactly one M/L while the cutting
        # face changes. A matching command string alone is unsafe here.
        for a, b in pairwise(frames):
            for key, source in a.sources.items():
                if (
                    key[0] not in pinned
                    and self.owner(key) is None
                    and key in b
                    and source != b.sources.get(key)
                    and signature(a[key]) == signature(b[key])
                ):
                    self.individual.add(key)

    def align(self, vm, scene, left, pose, right=None):
        """Rotate a closed ring without reversing it or exchanging contours."""
        for key, path in pose.items():
            if (
                key[1] != "surface"
                or self.owner(key) is None
                or not path.endswith("Z")
                or "A" in path
            ):
                continue
            ref = left
            if right is not None and ref.sources.get(key) != pose.sources.get(key):
                ref = right
            previous = ref.get(key)
            if (
                not previous
                or previous == path
                or ref.sources.get(key) != pose.sources.get(key)
                or path.count("M") != 1
                or previous.count("M") != 1
                or path.count("L") != previous.count("L")
            ):
                continue
            vm.charge(scene.shapes[key[0]].at, 1 + len(path) // 4, 16 * len(path))
            points = path[1:-1].split("L")
            x, y = map(float, previous[1:].split("L", 1)[0].split())
            distances = []
            for point in points:
                u, v = map(float, point.split())
                distances.append(math.hypot(x - u, y - v))
            start = distances.index(min(distances))
            if start:
                pose[key] = "M" + "L".join(points[start:] + points[:start]) + "Z"

    def check(self, vm, scene, interval, left, center, right, keys):
        self.probed[interval] = center
        i, lo, hi = interval
        mid = (lo + hi) * 0.5
        self.parents[i, lo, mid] = self.parents[i, mid, hi] = interval
        failed = False
        for k in keys:
            owner = self.owner(k)
            if owner is None:
                continue
            a, m, b = left.get(k), center.get(k), right.get(k)
            if m is not None:
                self.seen.setdefault(k, None)
            # Do not erase a short-lived appearance when a probe has no
            # remaining budget for its children.
            temporary = (a is None) == (b is None) != (m is None)
            cuts = self.failed[owner]
            if interval in cuts and not temporary:
                continue
            if (
                temporary
                or left.sources.get(k) != center.sources.get(k)
                or center.sources.get(k) != right.sources.get(k)
                or not _interpolates(
                    vm, scene.shapes[k[0]].at, a, m, b, self.compatible
                )
            ):
                cuts[interval] = temporary
                # A short crossing at a quarter point can be invisible at
                # both ends and at the midpoint of its parent interval.
                parent = self.parents.get(interval)
                while parent is not None and parent not in cuts:
                    cuts[parent] = False
                    parent = self.parents.get(parent)
                failed = True
        return failed

    def _smooth(self, vm, at, members, start, samples):
        """Drop redundant probes on a smooth side of a contact only if all
        tested positions still fit. Never remove authored samples or cuts.
        """
        if not samples:
            return
        lo, a = start
        hi, b = samples[-1]
        if len(samples) > 2 and all(
            _interpolates(
                vm,
                at,
                a.get(k),
                p.get(k),
                b.get(k),
                self.compatible,
                (t - lo) / (hi - lo),
            )
            for t, p in samples[:-1]
            for k in members
        ):
            yield hi, b, True
        else:
            for t, pose in samples[1::2]:
                yield t, pose, True

    def _segments(self, vm, at, members, owner, orbit, frames):
        # Explicit stack, keyed by authored interval as well as time: equal
        # keyTimes have distinct poses, including either side of a jump.
        failed = self.failed[owner]
        for i, right in enumerate(frames[1:]):
            todo = [(i, orbit.time(i), orbit.time(i + 1), right)]
            start = orbit.time(i), frames[i]
            smooth = []
            while todo:
                i, lo, hi, pose = todo.pop()
                interval = i, lo, hi
                if interval in failed:
                    center, temporary = self.probed[interval], failed[interval]
                    mid = (lo + hi) * 0.5
                    if (
                        temporary
                        or (i, lo, mid) in self.probed
                        or (i, mid, hi) in self.probed
                    ):
                        todo.append((i, mid, hi, pose))
                        todo.append((i, lo, mid, center))
                        continue
                if interval in self.probed and interval not in failed:
                    smooth.extend(
                        (((lo + hi) * 0.5, self.probed[interval]), (hi, pose))
                    )
                else:
                    yield from self._smooth(vm, at, members, start, smooth)
                    yield hi, pose, False
                    start, smooth = (hi, pose), []
            yield from self._smooth(vm, at, members, start, smooth)

    def tracks(self, vm, scene, frames, keys):
        groups = defaultdict(list)
        for channels in keys.values():
            for k in channels:
                owner = self.owner(k)
                if owner is not None:
                    groups[owner].append(k)
        tracks = {}
        for owner, members in groups.items():
            at = scene.shapes[members[0][0]].at
            clock = replace(scene.orbit, preserve_cuts=True)
            runs = list(self._segments(vm, at, members, owner, clock, frames))
            vm.charge(
                at, len(runs) * len(members), len(runs) * (128 + 16 * len(members))
            )
            # One discrete clock when there are no verified spans. Otherwise
            # duplicate only the unsafe boundaries, on every channel at once.
            linear = any(ok for _, _, ok in runs)
            times, poses = [clock.time(0)], [frames[0]]
            for t, pose, safe in runs:
                if linear and not safe and times[-1] < t:
                    times.append(t)
                    poses.append(poses[-1])
                times.append(t)
                poses.append(pose)
            if not linear or len(poses) != len(frames):
                clock = clock.aligned(times)
            elif vm.optimization == 2:
                clock = clock.expanded(times)
            for key in members:
                values = [p.get(key) for p in poses]
                if any(value is not None for value in values):
                    tracks[key] = clock, values, linear

        # Reassemble only islands of the same mesh and paint whose final
        # sample and cut schedules agree. Missing contours remain absent.
        matching = defaultdict(list)
        for key, (clock, _, linear) in tracks.items():
            if isinstance(key[2], Island):
                matching[key[0], key[2].paint, clock.times, linear].append(key)
        for islands in matching.values():
            if len(islands) < 2:
                continue
            first = islands[0]
            at = scene.shapes[first[0]].at
            clock, _, linear = tracks[first]
            rows = zip(*(tracks.pop(k)[1] for k in islands))
            values = [
                vm.build_string((d for d in row if d), at) or None for row in rows
            ]
            tracks[first] = clock, values, linear
        return tracks
