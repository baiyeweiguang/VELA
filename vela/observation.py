"""Read-only snapshots of committed VELA macro calls and drawing iterations."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass
from itertools import count
from types import MappingProxyType

from .svg.model import Element
from .syntax.walk import walk

Scalar = str | float | bool | None
Position = Mapping[str, str | int]


@dataclass(frozen=True, slots=True)
class Context:
    """Entry state. An id identifies this call or iteration within one compilation."""

    id: int
    name: str | None
    index: int | None
    source: Position
    definition: Position | None
    args: Mapping[str, Scalar]
    parent: Context | None


@dataclass(frozen=True, slots=True)
class Node:
    """An SVG element or a literal such as !text, before document-wide rewrites."""

    name: str
    source: Position
    attributes: Mapping[str, str]
    children: tuple[Node, ...]
    value: str | None = None
    target: str = ""


@dataclass(frozen=True, slots=True)
class Sound:
    """Scheduled interval on the global sample grid, without waveform buffers."""

    index: int
    source: Position
    track: int
    start_frame: int
    frames: int
    sample_rate: int
    sampled: bool


@dataclass(frozen=True, slots=True)
class Clock:
    samples: int
    times: tuple[float, ...] | None
    defaults: Mapping[str, str]


@dataclass(frozen=True, slots=True)
class Expansion(Context):
    """Outputs include nested calls. Direct 3D assembly has no SVG tree yet."""

    nodes: tuple[Node, ...] | None
    sounds: tuple[Sound, ...]
    timeline: Clock | None


def _attributes(attrs):
    return MappingProxyType({a.name: a.value for a in attrs})


def _selector(observe):
    if callable(observe):
        return lambda scope: observe
    if not isinstance(observe, Mapping):
        raise TypeError("observe must be a callback or a mapping of callbacks")
    callbacks = dict(observe)
    for key, fn in callbacks.items():
        qualified = isinstance(key, tuple) and len(key) == 2 and all(isinstance(s, str) for s in key)
        if not callable(fn) or not (key is None or isinstance(key, str) or qualified):
            raise TypeError("observe maps names, (file, name) pairs or None to callbacks")

    def select(scope):
        if scope.definition is not None:
            key = scope.definition["file"], scope.name
            if key in callbacks:
                return callbacks[key]
        return callbacks.get(scope.name)

    return select


class Observer:
    def __init__(self, observe, sources, rate):
        self.select = _selector(observe)
        self.sources = sources
        self.definitions = {}
        self.rate = rate
        self.ids = count()
        self.pending = 0
        self.nodes = {}
        self.sounds = {}

    def position(self, at):
        return MappingProxyType(self.sources.position(at))

    def index(self, program, graph):
        # Both VMs retain the original macro body even when imported under an alias.
        blocks = [unit.block for unit in graph.order] if graph else [program]
        self.definitions = {id(expr.args[2]): self.position(expr.at)
                            for expr in walk(blocks) if expr.kind == "macro"}

    def enter(self, parent, fn, at, index, args):
        definition = self.definitions[id(fn.body)] if fn else None
        scope = Context(next(self.ids), fn.name if fn else None, index, self.position(at),
                        definition, MappingProxyType(dict(args)), parent)
        if self.select(scope) is not None:
            self.pending += 1
        return scope

    def _trees(self, roots):
        # Children are complete on commit. Share their immutable snapshots with
        # enclosing expansions, without recursing through deep SVG documents.
        frozen = self.nodes
        stack = [(node, False) for node in reversed(roots)]
        while stack:
            node, visited = stack.pop()
            if id(node) in frozen:
                continue
            if not isinstance(node, Element):
                item = Node("!" + node.kind, self.position(node.offset), MappingProxyType({}), (),
                            node.value, node.target)
            elif not visited and node.children:
                stack.append((node, True))
                stack.extend((child, False) for child in reversed(node.children))
                continue
            else:
                item = Node(node.name, self.position(node.offset), _attributes(node.attributes),
                            tuple(frozen[id(c)][1] for c in node.children))
            # Keep the original alive until the last enclosing observer has
            # run. Temporary nodes in a projected plane can otherwise reuse ids.
            frozen[id(node)] = node, item
        return tuple(frozen[id(node)][1] for node in roots)

    def _sound(self, event):
        if event.index not in self.sounds:
            self.sounds[event.index] = Sound(
                event.index, self.position(event.at), event.track, event.start, event.frames,
                self.rate, event.channels is not None,
            )
        return self.sounds[event.index]

    def commit(self, batch):
        scope = batch.context
        callback = self.select(scope)
        if callback is not None:
            clock = batch.timeline
            callback(Expansion(
                scope.id, scope.name, scope.index, scope.source, scope.definition, scope.args, scope.parent,
                self._trees(batch.nodes) if batch.space is None else None,
                tuple(self._sound(e) for e in batch.events),
                Clock(clock.samples, clock.times, _attributes(clock.defaults)) if clock else None,
            ))
            self.pending -= 1
            if not self.pending:
                self.clear()

    def clear(self):
        self.pending = 0
        self.nodes.clear()
        self.sounds.clear()
