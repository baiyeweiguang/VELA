"""Position-independent syntax keys and input snapshots for replayable work."""

from __future__ import annotations

from dataclasses import astuple

from ..audio.extend.api import Wave
from ..space3d.extend.api import is_curve
from ..svg.geometry_api import QUERIES
from ..svg.matrix import Matrix
from ..svg.path_metrics import Path2D
from ..syntax.lexer import Token
from ..syntax.parser import Block, Expr
from ..syntax.walk import walk
from ..vm.binary import Bytes, TypedArray
from ..vm.builtins import Native
from ..vm.runtime import Closure
from ..vm.values import UNDEFINED, UNSET
from .store import digest, fingerprint


class Uncacheable(Exception):
    pass


DECLINE = (Uncacheable, RecursionError, OverflowError)


class Anchors:
    """Encode source positions by role in the current syntax, not absolute offset."""

    def __init__(self, positions=()):
        self.indices = {}
        self.positions = []
        for at in positions:
            self.add(at)

    def add(self, at):
        self.indices.setdefault(at, len(self.positions))
        self.positions.append(at)

    def index(self, at):
        if at not in self.indices:
            raise Uncacheable
        return self.indices[at]


class Syntax:
    def __init__(self):
        self.memo = {}

    def describe(self, node, params=()):
        # The parser owns the nodes for the lifetime of this build.
        key = id(node), id(params)
        if key not in self.memo:
            positions = []

            def flatten(item):
                if isinstance(item, Expr):
                    positions.append(item.at)
                    return ["expr", item.kind, flatten(item.args)]
                if isinstance(item, Token):
                    positions.append(item.offset)
                    return ["token", item.kind, item.value]
                if isinstance(item, Block):
                    return ["block", flatten(item.code)]
                if isinstance(item, (list, tuple)):
                    return [flatten(s) for s in item]
                return item

            code = fingerprint(flatten((params, node)))
            names = dict.fromkeys(n.args[0] for n in walk((params, node))
                                  if n.kind in ("id", "new"))
            self.memo[key] = code, positions, tuple(names)
        return self.memo[key]


def binding(env, name):
    # Look up without running program code or recursively notifying an observer.
    while env is not None:
        if name in env:
            return env[name]
        env = env.parent
    return None


def scalar(value):
    return value is None or type(value) in (bool, str, float)


class Snapshot:
    """Fingerprint values, captured cells and alias relationships in reading order.

    A closure's own environment may bypass the caller entirely, for instance in
    an inlined numeric kernel. Include all potential captures transitively.
    """

    def __init__(self, vm, anchors, restore=None):
        self.vm = vm
        self.anchors = anchors
        self.restore = restore or {}
        self.refs = {}
        self.keep = []
        self.initial = {}

    def ref(self, obj):
        key = id(obj)
        if key in self.refs:
            return ["ref", self.refs[key]]
        self.refs[key] = len(self.keep)
        self.keep.append(obj)

    def cell(self, env, name):
        cell = binding(env, name)
        if cell is None:
            return ["missing"]
        ref = self.ref(cell)
        if ref:
            return ref
        value = cell.value
        if cell.writable and scalar(value):
            self.initial[id(cell)] = value
            value = self.restore.get(id(cell), value)
        return ["cell", cell.writable, self.value(value)]

    def value(self, value):
        if value is None or type(value) in (bool, float, int, str):
            return value
        if value is UNSET:
            return ["unset"]
        if value is UNDEFINED:
            return ["undefined"]
        ref = self.ref(value)
        if ref:
            return ref
        if isinstance(value, Bytes):
            # Immutable data can key downstream work. Keep raw bytes out of
            # the JSON index and decline binary results in detached().
            return ["bytes", digest(value)]
        if isinstance(value, TypedArray):
            return ["typed", value.kind, self.vm.buffer_digest(value, value.data)]
        if type(value) is list:
            if not value or id(value) in self.restore:
                self.initial[id(value)] = None
                return ["array", []]
            return ["array", [self.value(x) for x in value]]
        if type(value) is dict:
            return ["object", [(k, self.value(x)) for k, x in value.items()]]
        if isinstance(value, Path2D):
            return ["path", value.source]
        if isinstance(value, Matrix):
            return ["matrix", value.values]
        if is_curve(self.vm, value):
            from ..space3d.extend.api import REVISION

            return ["curve", REVISION, value._snapshot()]
        if isinstance(value, Closure):
            code, positions, names = self.vm.syntax.describe(value.body, value.params)
            for at in positions:
                self.anchors.add(at)
            return ["fn", value.name, value.macro, value.scope, code,
                    [(name, self.cell(value.env, name)) for name in names]]
        if isinstance(value, Wave) or (type(value) is Native and value.name.startswith("std:audio.")):
            from ..audio.extend.api import REVISION

            # Event-local state is recreated. Direct calls outside an event
            # may have advanced a reader whose history cannot be replayed.
            rate = self.vm.audio_options.sample_rate
            if isinstance(value, Wave):
                if value in self.vm.audio_readers:
                    raise Uncacheable
                data = value.data
                if isinstance(data, memoryview):
                    # An identical byte sequence can describe mono or stereo PCM.
                    data = ["pcm", data.format, data.shape, self.vm.buffer_digest(value, data)]
                return ["audio", REVISION, rate, value.op, data,
                        [self.value(arg) for arg in value.args]]
            return ["native", value.name, REVISION, rate]
        if type(value) is Native and value.name.startswith("std:3d."):
            from ..space3d.extend.api import REVISION

            # project() can derive intrinsics and clipping from the current
            # canvas even when called through an alias or a captured closure.
            viewport = None
            if value.name == "std:3d.project" and self.vm.canvas is not None:
                viewport = {a.name: a.value for a in self.vm.canvas.attributes
                            if a.name in ("viewBox", "width", "height")}
            return ["native", value.name, REVISION, viewport]
        if type(value) is Native and value.name in ("camera", "camera.project"):
            scene = self.vm.last_scene
            if self.vm.active_scene or self.vm.canvas is None or scene is None:
                raise Uncacheable
            return [value.name, astuple(scene.camera)[:5], astuple(scene.lens), scene.viewport]
        if type(value) is Native and (value.name.startswith("js.") or value.name == "std:image.read"):
            # Recheck files and register dependencies on every build. A JS
            # handle can also observe or mutate arbitrary external state.
            # Reject captures here, including aliases nested in closures, so
            # neither lookup nor publication can skip the enclosing call.
            raise Uncacheable
        if type(value) is Native and value.name not in QUERIES and value.name != "mdct":
            return ["native", value.name]
        # Iterators, live transforms and opaque waveforms have hidden state.
        raise Uncacheable


class Reads:
    def __init__(self, vm, env, args, positions, restore=None):
        self.env = env
        self.args = args
        self.anchors = Anchors(positions)
        self.snapshot = Snapshot(vm, self.anchors, restore)
        self.explicit = self.snapshot.value(args)
        self.names = {}
        self.valid = True

    def observe(self, name):
        if self.valid and name not in self.names:
            try:
                self.names[name] = self.snapshot.cell(self.env, name)
            except DECLINE:
                self.valid = False

    def key(self):
        if not self.valid:
            raise Uncacheable
        return fingerprint([self.explicit, self.names])

    def loop_writes(self):
        # A loop can advance a scalar recurrence or fill an empty array.
        # Identify targets by traversal index, preserving aliases on replay.
        writes = []
        for key, initial in self.snapshot.initial.items():
            index = self.snapshot.refs[key]
            target = self.snapshot.keep[index]
            if isinstance(target, list):
                if target:
                    writes.append((index, list(target)))
            elif target.value is not initial and scalar(target.value):
                writes.append((index, target.value))
        return writes

    def unchanged(self, loop=False):
        if not self.valid:
            return False
        # Compare everything except the outputs we can replay. A scalar
        # replaced with an object will still fail the identity check below.
        restore = self.snapshot.initial if loop else None
        after = Reads(self.snapshot.vm, self.env, self.args, (), restore)
        for name in self.names:
            after.observe(name)
        # Swapping two equal-looking objects is observable through an alias.
        return (after.valid and self.snapshot.refs == after.snapshot.refs
                and self.key() == after.key())


def detached(value, reads):
    """A returned tree must own all of its objects. Preserve === semantics."""
    seen = set()

    def visit(x):
        if scalar(x):
            return
        if type(x) not in (list, dict) or id(x) in seen or id(x) in reads.snapshot.refs:
            raise Uncacheable
        seen.add(id(x))
        for child in (x if isinstance(x, list) else x.values()):
            visit(child)

    visit(value)
    return value
