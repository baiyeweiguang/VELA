"""VELA's XML tree. Offsets are zero-based Unicode character indices in source."""

from __future__ import annotations

from dataclasses import dataclass, field

from typing import Any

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
    drawing: Any | None = field(default=None, repr=False, compare=False)

    @property
    def local(self) -> str:
        return self.name.split(":")[-1]


@dataclass
class Document:
    nodes: list[Element | Literal] = field(default_factory=list)


def from_rows(rows, bases=(0,), ids=None):
    """Materialize a mutable XML tree from the native preorder traversal."""
    document = Document()
    parents = [(document.nodes, len(rows), {"xml": XML})]
    for name, namespace, attrs, at, value, target, count, file, trace, calls in rows:
        while parents[-1][1] == 0:
            parents.pop()
        output, remaining, scope = parents[-1]
        parents[-1] = output, remaining - 1, scope
        base = bases[file] if file < len(bases) else 0
        if name.startswith("!"):
            output.append(Literal(name[1:], value, at + base, target))
            continue
        declarations = {k[6:]: v for k, v, _ in attrs if k.startswith("xmlns:")}
        if declarations:
            scope = {**scope, **declarations}
        attributes = []
        for k, v, pos in attrs:
            if ids is not None and k in ("id", "xml:id"):
                ids.add(v)
            prefix, _, _ = k.rpartition(":")
            uri = XMLNS if k == "xmlns" or prefix == "xmlns" else scope.get(prefix, "")
            attributes.append(Attribute(k, v, pos + base, uri))
        # One primitive can produce many SVG fragments. The expansion trace
        # keeps successive calls at the same source position independent.
        drawing = file, at, tuple(trace)
        node = Element(name, namespace, attributes, at + base, drawing=drawing)
        output.append(node)
        if count:
            parents.append((node.children, count, scope))
    return document


def event_rows(nodes):
    for n in nodes:
        attrs = [(k, v, n["offsets"].get(k, n["at"])) for k, v in n["attrs"].items()]
        yield (n["name"], n["namespace"], attrs, n["at"], n["value"], n["target"],
               n["count"], n["file"], n["trace"], n["calls"])
