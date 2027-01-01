"""Synchronized outputs from one native compilation."""

from dataclasses import asdict, dataclass, field

from ..audio import AudioBuffer
from ..compiler import Compiler


@dataclass(frozen=True)
class VisualTiming:
    kind: str  # static, finite, indefinite, unknown
    end: float | None = None
    declared: bool = False


@dataclass(frozen=True)
class CompiledMedia:
    svg: bytes
    audio: AudioBuffer | None
    timing: VisualTiming
    manifest: dict
    _delivery: object = field(default=None, repr=False, compare=False)


def compiled_media(vm, svg):
    timing = VisualTiming(**vm.timing)
    manifest = vm.manifest(svg)
    manifest["timing"] = asdict(timing)
    return CompiledMedia(svg, vm.audio, timing, manifest, vm._delivery)


def compile_media(source, **options):
    """Compile once. All exporters consume this result without re-entering the VM."""
    vm = Compiler(source, **options)
    return compiled_media(vm, vm.compile())
