"""VELA's XML tree. Offsets are zero-based Unicode character indices in source."""

from __future__ import annotations

from dataclasses import dataclass, field

from .sources import Source

SVG = "http://www.w3.org/2000/svg"
XML = "http://www.w3.org/XML/1998/namespace"
XMLNS = "http://www.w3.org/2000/xmlns/"
XLINK = "http://www.w3.org/1999/xlink"


class VelaError(ValueError):
    def __init__(self, offset: int, message: str, code: str = "E_PARSE"):
        super().__init__(message)
        self.offset = offset
        self.code = code
        self.details: dict = {}
        self.seed: int | None = None
        self.frame: int | None = None
        self.stack: tuple[tuple[str, int], ...] = ()
        self.origin: tuple[str, int] | None = None
        self.sources = self.source_file = self.file = None

    def diagnostic(self, source: str = "", filename="<input>") -> dict:
        src = self.source_file or Source(str(filename), source)
        lines = src.starts

        def location(at):
            if self.sources:
                return self.sources.position(at)
            position = src.position(at)
            position.pop("file")
            return position

        chain = []
        via = src.via
        while via is not None:
            chain.append(self.sources.position(via))
            via = self.sources.lookup(via).via
        pos = src.position(self.offset)
        start = lines[pos["line"] - 1]
        end = lines[pos["line"]] if pos["line"] < len(lines) else len(src.text)
        return {
            **pos,
            **self.details,
            **({"imports": chain[::-1]} if chain else {}),
            "code": self.code,
            **({"seed": self.seed} if self.seed is not None else {}),
            **({"frame": self.frame} if self.frame is not None else {}),
            "message": str(self),
            "snippet": src.text[start:end].rstrip("\r\n"),
            "runtime_checked": False,
            "calls": [{"name": name, **location(at)} for name, at in self.stack],
            "node": {"name": self.origin[0], **location(self.origin[1])} if self.origin else None,
        }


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
