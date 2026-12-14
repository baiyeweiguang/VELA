"""VELA 0.5 → SVG and optional audio. Also accepts 0.2, 0.3 and 0.4 documents."""

from .audio import AudioBuffer, AudioOptions
from .compiler import Compiler, compile_svg, parse
from .export import ExportReport, export_assets, export_html, export_wav
from .formatting import format_source
from .importer import import_svg
from .media import CompiledMedia, VisualTiming, compile_media
from .model import Document, VelaError
from .optimizer import optimize
from .parser import Parser
from .runtime import Limits
from .serializer import serialize

__all__ = [
    "AudioBuffer",
    "AudioOptions",
    "CompiledMedia",
    "Compiler",
    "Document",
    "ExportReport",
    "Limits",
    "Parser",
    "VelaError",
    "VisualTiming",
    "compile_media",
    "compile_svg",
    "export_assets",
    "export_html",
    "export_wav",
    "format_source",
    "import_svg",
    "optimize",
    "parse",
    "serialize",
]
