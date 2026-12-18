"""Read-only snapshots of committed VELA macro calls and drawing iterations."""

from __future__ import annotations

import json
from collections.abc import Mapping
from dataclasses import dataclass
from types import MappingProxyType

from .common.sources import Source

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
    """Convert one synchronous native expansion into immutable Python records."""

    def __init__(self, observe, sources, rate):
        self.select = _selector(observe)
        self.files = list(sources.files)
        self.rate = rate
        self.nodes = {}
        self.sounds = {}

    def clear(self):
        self.nodes.clear()
        self.sounds.clear()

    @staticmethod
    def context(data, parent):
        return Context(data["id"], data["name"], data["index"], MappingProxyType(data["source"]),
                       MappingProxyType(data["definition"]) if data["definition"] else None,
                       MappingProxyType(data["args"]), parent)

    def position(self, item):
        source = self.files[item["file"]]
        return MappingProxyType(source.position(item["at"]))

    def tree(self, roots):
        # Share immutable child snapshots with the enclosing macro or iteration.
        result = []
        for item in reversed(roots):
            count = item["count"]
            children = tuple(reversed(result[-count:])) if count else ()
            if count:
                del result[-count:]
            key = (item["file"], item["at"], tuple(item["trace"]), item["name"],
                   tuple(item["attrs"].items()), item["value"], item["target"], tuple(map(id, children)))
            if key not in self.nodes:
                value = item["value"] if item["name"].startswith("!") else None
                self.nodes[key] = Node(item["name"], self.position(item), MappingProxyType(item["attrs"]),
                                       children, value, item["target"])
            result.append(self.nodes[key])
        return tuple(reversed(result))

    def sound(self, item):
        index = item["index"]
        if index not in self.sounds:
            self.sounds[index] = Sound(index, self.position(item), item["track"], item["start"],
                                       item["frames"], self.rate, item["channels"] is not None)
        return self.sounds[index]

    def __call__(self, payload):
        data = json.loads(payload)
        for source in data["files"][len(self.files):]:
            self.files.append(Source(source["name"], source["text"]))
        parent = None
        for context in data["contexts"]:
            parent = self.context(context, parent)
        scope = self.context(data, parent)
        callback = self.select(scope)
        if callback is not None:
            clock = data["timeline"]
            if clock:
                times = tuple(clock["times"]) if clock["times"] is not None else None
                clock = Clock(clock["samples"], times, MappingProxyType(clock["defaults"]))
            callback(Expansion(scope.id, scope.name, scope.index, scope.source, scope.definition, scope.args,
                               parent, self.tree(data["nodes"]) if "nodes" in data else None,
                               tuple(map(self.sound, data["sounds"])), clock))
        if parent is None:
            self.clear()
