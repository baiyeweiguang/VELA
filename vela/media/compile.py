"""One evaluation produces the original SVG, a fixed mix and a visual time bound."""

from __future__ import annotations

import math
import re
from dataclasses import asdict, dataclass

from ..audio.core.pcm import AudioBuffer
from ..compiler import Compiler
from ..svg.checks import ANIMATIONS, NUMBER, clock_seconds
from ..svg.model import SVG, Literal


@dataclass(frozen=True)
class VisualTiming:
    kind: str  # static, finite, indefinite, unknown
    end: float | None = None


@dataclass(frozen=True)
class CompiledMedia:
    svg: bytes
    audio: AudioBuffer | None
    timing: VisualTiming
    manifest: dict


def _animation_end(attrs):
    """Bound simple SMIL clocks. Complex timing must not silently shorten a work."""
    if attrs.keys() & {"min", "max"}:
        return None
    begin = clock_seconds(attrs.get("begin", "0"), signed=True)
    end = clock_seconds(attrs.get("end", "indefinite"), signed=True)
    dur = clock_seconds(attrs.get("dur", "indefinite"))
    repeat = clock_seconds(attrs.get("repeatDur", "indefinite"))
    if None in (begin, end, dur, repeat) or not math.isfinite(begin) or min(dur, repeat) <= 0:
        return None
    count = attrs.get("repeatCount", "indefinite" if "repeatDur" in attrs else "1")
    if count == "indefinite":
        count = math.inf
    elif not NUMBER.fullmatch(count) or not 0 < (count := float(count)) < math.inf:
        return None
    return max(0.0, min(end, begin + min(dur * count, repeat)))


_CSS_MOTION = re.compile(r"animation|transition|@(?:keyframes|import)|\\", re.IGNORECASE)


def visual_timing(document):
    """Analyze the emitted tree, including generated animations. Never run CSS or JS."""
    stack = document.nodes.copy()
    latest = None
    while stack:
        node = stack.pop()
        if isinstance(node, Literal):
            if node.kind == "raw-svg" or node.kind == "pi" and node.target == "xml-stylesheet":
                return VisualTiming("unknown")
            continue
        if node.namespace != SVG or node.local in ("script", "foreignObject", "discard"):
            return VisualTiming("unknown")
        attrs = {a.name: a.value.strip() for a in node.attributes}
        if any(k.lower().startswith("on") for k in attrs) or _CSS_MOTION.search(attrs.get("style", "")):
            return VisualTiming("unknown")
        if node.local == "style":
            css = "".join(c.value for c in node.children if isinstance(c, Literal))
            if _CSS_MOTION.search(css):
                return VisualTiming("unknown")
        if node.local in ANIMATIONS or node.local in ("set", "animateColor"):
            end = _animation_end(attrs)
            if end is None:
                return VisualTiming("unknown")
            latest = max(latest or 0.0, end)
        stack.extend(node.children)
    if latest is None:
        return VisualTiming("static")
    if math.isinf(latest):
        return VisualTiming("indefinite")
    return VisualTiming("finite", latest)


def compiled_media(vm, svg):
    timing = visual_timing(vm.document)
    manifest = vm.manifest(svg)
    manifest["timing"] = asdict(timing)
    return CompiledMedia(svg, vm.audio, timing, manifest)


def compile_media(source, **options):
    """Compile once. All exporters consume this result without re-entering the VM."""
    vm = Compiler(source, **options)
    return compiled_media(vm, vm.compile())
