"""Lossless structured XML import. Expat is used without entity loading."""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from xml.parsers import expat

from ..common.errors import VelaError
from ..compiler import compile_svg
from ..svg.model import SVG, XML, Document, Literal
from ..svg.structure import SIGNATURES, element
from ..syntax.formatting import format_source
from ..syntax.lexer import ATOM, Token, check_name
from ..syntax.parser import RESERVED, VERSION


def read_xml(source: str | bytes) -> Document:
    doc = Document()
    parser = expat.ParserCreate()
    parser.ordered_attributes = True
    parser.buffer_text = True
    stack = [(doc.nodes, {"xml": XML})]
    cdata = None

    def offset():
        return parser.CurrentByteIndex

    def start(tag, attrs):
        at = offset()
        named = [
            (Token("word", key, at), Token("string", value, at))
            for key, value in zip(attrs[::2], attrs[1::2])
        ]
        name = Token("word", tag, at)
        check_name(name)
        for k, _ in named:
            check_name(k)
        node, scope = element(name, [], named, stack[-1][1])
        if len(stack) == 1 and (node.namespace, node.local) != (SVG, "svg"):
            raise VelaError(at, "Expected an svg root in the SVG namespace", "E_XML")
        stack[-1][0].append(node)
        stack.append((node.children, scope))

    def literal(kind, value, target=""):
        nodes = stack[-1][0]
        if kind == "text" and nodes and isinstance(nodes[-1], Literal) and nodes[-1].kind == kind:
            value = nodes.pop().value + value
        nodes.append(Literal(kind, value, offset(), target))

    def data(value):
        if cdata is None:
            literal("text", value)
        else:
            cdata.append(value)

    def outer(value):
        if value.strip(" \t\r\n"):
            raise VelaError(offset(), "Cannot preserve XML content losslessly", "E_XML")
        literal("text", value.replace("\r\n", "\n").replace("\r", "\n"))

    def begin_cdata():
        nonlocal cdata
        cdata = []

    def end_cdata():
        nonlocal cdata
        literal("cdata", "".join(cdata))
        cdata = None

    def doctype(*_):
        raise VelaError(offset(), "Structured import does not parse DTDs. Use !raw-svg explicitly", "E_UNSUPPORTED")

    parser.StartElementHandler = start
    parser.EndElementHandler = lambda tag: stack.pop()
    parser.CharacterDataHandler = data
    parser.StartCdataSectionHandler = begin_cdata
    parser.EndCdataSectionHandler = end_cdata
    parser.CommentHandler = lambda value: literal("comment", value)
    parser.ProcessingInstructionHandler = lambda key, value: literal("pi", value, key)
    parser.DefaultHandler = outer
    parser.XmlDeclHandler = lambda *_: None
    parser.StartDoctypeDeclHandler = doctype

    def position(byte):
        raw = source.encode("utf-8") if isinstance(source, str) else source
        return len(raw[: max(0, byte)].decode("utf-8", "replace"))

    try:
        parser.Parse(source, True)
    except VelaError as exc:
        exc.offset = position(exc.offset)
        raise
    except (expat.ExpatError, LookupError, ValueError) as exc:
        raise VelaError(position(parser.ErrorByteIndex), str(exc), "E_XML") from None
    return doc


def key(node):
    if isinstance(node, Literal):
        return node.kind, node.target, node.value
    attrs = tuple(sorted((a.namespace, a.name, a.value) for a in node.attributes))
    return ("element", node.namespace, node.name, attrs, tuple(key(n) for n in node.children))


def signature(doc):
    return tuple(key(node) for node in doc.nodes)


def equivalent(left, right):
    return signature(read_xml(left)) == signature(read_xml(right))


def quote(text):
    return json.dumps(text, ensure_ascii=False)


def xml_name(name):
    return quote(name) if name in RESERVED or "--" in name else name


def atom(value):
    if ATOM.fullmatch(value) and not value.startswith(("//", "...")):
        return value
    if len(value) > 8 and "\n" in value and '"""' not in value and not value.endswith('"'):
        return '"""' + value + '"""'
    return quote(value)


def raw_text(value):
    """Choose the shortest delimiter whose closing sequence is absent."""
    markers = {match[1] for match in re.finditer(r"\|(=*)\}", value)}
    marker = ""
    while marker in markers:
        marker += "="
    return "{" + marker + "|" + value + "|" + marker + "}"


def attributes(node, root=False):
    attrs = {a.name: a.value for a in node.attributes}
    if root and node.name == "svg" and attrs.get("xmlns") == SVG:
        del attrs["xmlns"]
    fields = SIGNATURES.get(node.local, ()) if node.namespace == SVG else ()
    args = []
    if all(name in attrs for name in fields):
        args = [attrs.pop(name) for name in fields]
    return args, attrs


@dataclass
class Plan:
    definitions: list = field(default_factory=list)
    values: dict = field(default_factory=dict)
    groups: list = field(default_factory=list)
    macros: dict = field(default_factory=dict)

    def value(self, v):
        return self.values.get(v) or atom(v)

    def render(self, node, root=False):
        if isinstance(node, Literal):
            target = " " + node.target if node.target else ""
            return f"!{node.kind}{target} {self.value(node.value)};"
        if self.macros and (name := self.macros.get(key(node))):
            return name + "();"
        args, attrs = attributes(node, root)
        parts = [xml_name(node.name), *map(self.value, args)]
        for group, name in self.groups:
            if group <= attrs.items():
                parts.append("..." + name)
                for k, _ in group:
                    del attrs[k]
        parts.extend(f"{xml_name(k)}={self.value(v)}" for k, v in attrs.items())
        tag = " ".join(parts)
        if not node.children:
            return tag + ";"
        if len(node.children) == 1:
            child = node.children[0]
            if isinstance(child, Literal) and child.kind == "text" and child.value not in self.values:
                return tag + raw_text(child.value)
        return tag + "{" + "".join(self.render(n) for n in node.children) + "}"

    def source(self, doc, version=VERSION):
        return (
            f"!vela {version};"
            + "".join(self.definitions)
            + "".join(self.render(n, True) for n in doc.nodes)
        )


def import_svg(source: str | bytes, *, compact=False, fidelity="exact"):
    if fidelity != "exact":
        raise VelaError(0, "Only exact fidelity is supported", "E_UNSUPPORTED")
    doc = read_xml(source)
    text = format_source(Plan().source(doc), compact)
    if signature(doc) != signature(read_xml(compile_svg(text))):
        raise VelaError(0, "The imported document has a different structure after round-trip compilation", "E_XML")
    return text
