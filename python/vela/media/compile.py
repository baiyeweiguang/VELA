"""Synchronized outputs from one native compilation."""

from dataclasses import asdict, dataclass

from ..audio import AudioBuffer
from ..compiler import Compiler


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


def compiled_media(vm, svg):
    timing = VisualTiming(**vm.timing)
    manifest = vm.manifest(svg)
    manifest["timing"] = asdict(timing)
    return CompiledMedia(svg, vm.audio, timing, manifest)


def compile_media(source, **options):
    """Compile once. All exporters consume this result without re-entering the VM."""
    vm = Compiler(source, **options)
    return compiled_media(vm, vm.compile())
