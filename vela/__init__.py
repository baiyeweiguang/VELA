"""VELA 0.3 → SVG. Also accepts 0.2 documents."""

from .compiler import Compiler, compile_svg, parse
from .formatting import format_source
from .importer import import_svg
from .model import Document, VelaError
from .optimizer import optimize
from .parser import Parser
from .runtime import Limits
from .serializer import serialize

__all__ = [
    "Compiler",
    "Document",
    "Limits",
    "Parser",
    "VelaError",
    "compile_svg",
    "parse",
    "serialize",
    "format_source",
    "import_svg",
    "optimize",
]
