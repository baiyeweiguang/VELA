"""VELA's XML tree. Offsets are zero-based Unicode character indices in source."""

from __future__ import annotations

from dataclasses import dataclass, field

from ..provenance import Drawing

SVG = "http://www.w3.org/2000/svg"
XML = "http://www.w3.org/XML/1998/namespace"
XMLNS = "http://www.w3.org/2000/xmlns/"
XLINK = "http://www.w3.org/1999/xlink"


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
    drawing: Drawing | None = field(default=None, repr=False, compare=False)

    @property
    def local(self) -> str:
        return self.name.split(":")[-1]


@dataclass
class Document:
    nodes: list[Element | Literal] = field(default_factory=list)
