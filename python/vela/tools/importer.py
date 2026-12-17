"""Native structured SVG import and XML equivalence checks."""

from .. import _core
from .._binding import invoke
from ..common.errors import VelaError
from ..svg.model import Document, Literal, from_rows


def _bytes(source):
    return source.encode() if isinstance(source, str) else source


def read_xml(source: str | bytes) -> Document:
    return from_rows(invoke(_core.read_xml, _bytes(source)))


def import_svg(source: str | bytes, *, compact=False, fidelity="exact"):
    if fidelity != "exact":
        raise VelaError(0, "Only exact fidelity is supported", "E_UNSUPPORTED")
    return invoke(_core.import_svg, _bytes(source), compact)


def key(node):
    if isinstance(node, Literal):
        return node.kind, node.target, node.value
    attrs = tuple(sorted((a.namespace, a.name, a.value) for a in node.attributes))
    return ("element", node.namespace, node.name, attrs, tuple(key(n) for n in node.children))


def signature(doc):
    return tuple(key(node) for node in doc.nodes)


def equivalent(left, right):
    return signature(read_xml(left)) == signature(read_xml(right))
