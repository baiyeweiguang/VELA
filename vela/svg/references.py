"""Advisory checks for common local fragment and SMIL references. No fetching."""

import re
from urllib.parse import unquote

from .model import SVG, XLINK, XML, Element, Literal

URL_ATTRS = {
    "fill",
    "stroke",
    "clip-path",
    "mask",
    "filter",
    "cursor",
    "marker",
    "marker-start",
    "marker-mid",
    "marker-end",
    "style",
    "color-profile",
    "shape-inside",
    "shape-subtract",
    "offset-path",
}
# Skip CSS comments and quoted literals outside url(). Escaped CSS identifiers
# and dynamically constructed URLs need a CSS engine and are out of scope.
CSS_TOKEN = re.compile(
    r"""(?<![\w-])url\(\s*(['"]?)#([^\s'"()\\]+)\1\s*\)"""
    r"""|/\*.*?\*/|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'""",
    re.IGNORECASE | re.DOTALL,
)
TIMING = re.compile(r"\s*([^\s.;]+)\.([a-zA-Z_][\w-]*)(?:\(\d+\))?\s*(?:[+-]|$)")


class References:
    def __init__(self):
        self.ids: set[str] = set()
        self.pending: dict[str, int] = {}
        self.duplicates: list[tuple[str, int]] = []

    def reference(self, name: str, offset: int) -> None:
        if name and name not in self.ids:
            self.pending.setdefault(name, offset)

    def css(self, value: str, offset: int) -> None:
        for match in CSS_TOKEN.finditer(value):
            if match[2]:
                self.reference(unquote(match[2]), offset)

    def register(self, node: Element) -> None:
        for attr in node.attributes:
            name = attr.name.split(":")[-1]
            value = attr.value
            if name == "id" and attr.namespace in ("", XML):
                if value in self.ids:
                    self.duplicates.append((value, attr.offset))
                self.ids.add(value)
                self.pending.pop(value, None)
            elif name == "href" and attr.namespace in ("", XLINK) and value.strip().startswith("#"):
                fragment = unquote(value.strip()[1:])
                # SVG view specifications select a viewport directly.
                if (
                    node.namespace == SVG
                    and fragment.startswith("svgView(")
                    and fragment.endswith(")")
                ):
                    continue
                self.reference(fragment, attr.offset)
            elif attr.name in URL_ATTRS:
                self.css(value, attr.offset)
            elif node.namespace == SVG and attr.name in ("begin", "end"):
                for item in value.split(";"):
                    match = TIMING.match(item)
                    if match:
                        self.reference(match[1], attr.offset)

    def close(self, node: Element) -> None:
        if node.local == "style" and node.namespace == SVG:
            css = "".join(
                n.value
                for n in node.children
                if isinstance(n, Literal) and n.kind in ("text", "cdata")
            )
            self.css(css, node.offset)
