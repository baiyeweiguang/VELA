"""Serialize an evaluated, possibly edited, Document using native XML output."""
from .. import _core
from .._binding import invoke
from .model import Document, Literal


def serialize(document: Document) -> bytes:
    rows = []
    stack = list(reversed(document.nodes))
    while stack:
        node = stack.pop()
        if isinstance(node, Literal):
            rows.append(("!" + node.kind, [], node.value, node.target, 0))
        else:
            attrs = [(a.name, a.value) for a in node.attributes]
            rows.append((node.name, attrs, "", "", len(node.children)))
            stack.extend(reversed(node.children))
    return invoke(_core.serialize, rows)
