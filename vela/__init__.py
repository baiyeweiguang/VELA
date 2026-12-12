"""Deterministic VELA 0.1 → SVG compiler."""
from .model import Document, VelaError
from .parser import Parser, parse
from .serializer import serialize


def compile_svg(source: str) -> bytes:
    return serialize(parse(source))


__all__ = ["Document", "Parser", "VelaError", "compile_svg", "parse", "serialize"]
