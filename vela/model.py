"""VELA's XML tree. Offsets are zero-based Unicode character indices in source."""
from __future__ import annotations

from dataclasses import dataclass, field

SVG = "http://www.w3.org/2000/svg"
XML = "http://www.w3.org/XML/1998/namespace"
XMLNS = "http://www.w3.org/2000/xmlns/"
XLINK = "http://www.w3.org/1999/xlink"


class VelaError(ValueError):
    def __init__(self, offset: int, message: str):
        super().__init__(message)
        self.offset = offset


@dataclass(frozen=True)
class Attribute:
    name: str
    value: str
    offset: int
    namespace: str = ""


@dataclass(frozen=True)
class Literal:
    kind: str  # text, comment, pi, cdata, raw-svg
    value: str
    offset: int
    target: str = ""


@dataclass
class Element:
    name: str
    namespace: str
    attributes: list[Attribute]
    offset: int
    children: list[Element | Literal] = field(default_factory=list)

    @property
    def local(self) -> str:
        return self.name.split(":")[-1]


@dataclass
class Document:
    nodes: list[Element | Literal] = field(default_factory=list)


@dataclass(frozen=True)
class Step:
    kind: str
    name: str
    offset: int
