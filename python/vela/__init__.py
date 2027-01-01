"""Compile VELA programs to SVG and optional audio."""

from .audio import AudioBuffer, AudioOptions
from .common.errors import VelaError
from .compiler import Compiler, compile_svg, parse
from .media import CompiledMedia, VisualTiming, compile_media
from .media.export import ExportReport, export_assets, export_html, export_wav
from .modules import FileModules
from .sdk import Engine, Value, undefined
from .observation import Expansion
from .svg.model import Document
from .svg.serializer import serialize
from .syntax.formatting import format_source
from .syntax.parser import Parser
from .tools.importer import import_svg
from .tools.optimizer import optimize
from .vm.runtime import Limits

__all__ = [
    "AudioBuffer",
    "AudioOptions",
    "CompiledMedia",
    "Compiler",
    "Document",
    "Engine",
    "Value",
    "undefined",
    "Expansion",
    "ExportReport",
    "FileModules",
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
