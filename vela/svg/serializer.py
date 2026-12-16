"""XML serialization without indentation, attribute inference or evaluation."""

import re
from collections.abc import Iterator

from ..common.errors import VelaError
from .model import Document, Element, Literal

TEXT = str.maketrans({"&": "&amp;", "<": "&lt;", ">": "&gt;", "\r": "&#13;"})
ATTRIBUTE = {**TEXT, ord('"'): "&quot;", ord("\n"): "&#10;", ord("\t"): "&#9;"}
ENCODING = re.compile(r"""^\ufeff?<\?xml\s+[^?]*?\bencoding\s*=\s*['"]([A-Za-z][\w.-]*)['"]""")


def _markup(node: Literal) -> str:
    if node.kind == "comment":
        return f"<!--{node.value}-->"
    if node.kind == "cdata":
        return f"<![CDATA[{node.value}]]>"
    if node.kind == "pi":
        data = " " + node.value if node.value else ""
        return f"<?{node.target}{data}?>"
    return node.value.translate(TEXT)


def _parts(document: Document, replacements=None) -> Iterator[str]:
    # Character references are not legal outside the root. The compiler has
    # already restricted these nodes to XML whitespace.
    stack = [
        n.value if isinstance(n, Literal) and n.kind == "text" else n for n in reversed(document.nodes)
    ]
    while stack:
        item = stack.pop()
        if isinstance(item, str):
            yield item
        elif isinstance(item, Element):
            # Measure proposed SVG rewrites without modifying the live source tree.
            if replacements:
                item = replacements.get(id(item), item)
            yield "<" + item.name
            for attr in item.attributes:
                yield f' {attr.name}="{attr.value.translate(ATTRIBUTE)}"'
            if item.children:
                yield ">"
                stack.append(f"</{item.name}>")
                stack.extend(reversed(item.children))
            else:
                yield "/>"
        else:
            yield _markup(item)


def serialize(document: Document) -> bytes:
    """Output UTF-8, except when an opaque whole document declares its encoding."""
    first = document.nodes[0]
    if isinstance(first, Literal) and first.kind == "raw-svg":
        match = ENCODING.match(first.value)
        encoding = match[1] if match else "utf-8"
        try:
            return first.value.encode(encoding)
        except (LookupError, UnicodeError) as error:
            raise VelaError(first.offset, f"Cannot encode !raw-svg as {encoding} ({error})") from None
    return "".join(_parts(document)).encode("utf-8")
