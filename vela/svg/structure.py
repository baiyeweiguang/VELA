"""Resolve declarations before expanding SVG shorthand, regardless of attribute order."""

from ..syntax.lexer import Token
from .model import SVG, XML, XMLNS, Attribute, Element

SIGNATURES = {
    "svg": ("viewBox",),
    "rect": ("x", "y", "width", "height"),
    "circle": ("cx", "cy", "r"),
    "ellipse": ("cx", "cy", "rx", "ry"),
    "line": ("x1", "y1", "x2", "y2"),
    "polygon": ("points",),
    "polyline": ("points",),
    "path": ("d",),
    "text": ("x", "y"),
    "tspan": ("x", "y"),
    "image": ("x", "y", "width", "height"),
    "foreignObject": ("x", "y", "width", "height"),
    "use": ("href",),
    "mpath": ("href",),
    "textPath": ("href",),
    "stop": ("offset", "stop-color"),
    "linearGradient": ("x1", "y1", "x2", "y2"),
    "radialGradient": ("cx", "cy", "r"),
    "animate": ("attributeName",),
    "set": ("attributeName",),
    "animateTransform": ("attributeName", "type"),
    "animateMotion": ("path",),
}


def declaration(name: str) -> bool:
    return name == "xmlns" or name.startswith("xmlns:")


def bind(scope: dict[str, str], key: Token, value: Token) -> None:
    prefix = key.value.partition(":")[2]
    uri = value.value
    if prefix == "xmlns" or uri == XMLNS or (prefix == "xml") != (uri == XML) or (prefix and not uri):
        raise value.error(f"Invalid namespace binding {key.value}={uri!r}", "E_NAMESPACE")
    scope[prefix] = uri


def expand(scope: dict[str, str], token: Token, attribute=False) -> tuple[str, str]:
    prefix, sep, local = token.value.partition(":")
    if not sep:
        return ("" if attribute else scope.get("", "")), prefix
    if prefix not in scope:
        raise token.error(f"Undeclared namespace prefix '{prefix}'", "E_NAMESPACE")
    return scope[prefix], local


def element(
    tag: Token, args: list[Token], named: list[tuple[Token, Token]], parent: dict[str, str] | None
) -> tuple[Element, dict[str, str]]:
    root = parent is None
    scope = {"xml": XML} if root else parent
    attrs = []
    declarations = set()
    for key, value in named:
        if declaration(key.value):
            if key.value in declarations:
                raise key.error(f"Duplicate declaration of {key.value}", "E_NAMESPACE")
            if not declarations:
                scope = scope.copy()
            declarations.add(key.value)
            bind(scope, key, value)
    if root and tag.value == "svg" and "xmlns" not in declarations:
        scope[""] = SVG
        attrs.append(Attribute("xmlns", SVG, tag.offset, XMLNS))

    uri, local = expand(scope, tag)
    if root and (uri, local) != (SVG, "svg"):
        raise tag.error("The root must be an svg element in the SVG namespace", "E_XML")
    signature = SIGNATURES.get(local) if uri == SVG else None
    # Named fields retain their first slot, like properties in an object spread.
    # Positional slots are reserved, and different prefixes cannot alias a slot.
    slots = {}
    if args:
        if not signature:
            raise args[0].error(f"{tag.value} does not accept positional arguments. Use named attributes")
        if len(args) > len(signature):
            raise args[len(signature)].error(
                f"{tag.value} accepts at most {len(signature)} positional arguments"
                f" ({' '.join(signature)}), got {len(args)}"
            )
        for name, arg in zip(signature, args):
            slots[("", name)] = None
            attrs.append(Attribute(name, arg.value, arg.offset))

    for key, value in named:
        if declaration(key.value):
            namespace = XMLNS
        else:
            expanded = expand(scope, key, attribute=True)
            namespace = expanded[0]
            if expanded in slots:
                index = slots[expanded]
                if index is None:
                    raise key.error(f"Attribute {key.value} conflicts with a positional argument", "E_DUP_ATTR")
                if attrs[index].name != key.value:
                    raise key.error(f"Attributes {key.value} and {attrs[index].name} resolve to the same XML attribute", "E_DUP_ATTR")
                attrs[index] = Attribute(key.value, value.value, key.offset, namespace)
                continue
            slots[expanded] = len(attrs)
        attrs.append(Attribute(key.value, value.value, key.offset, namespace))
    return Element(tag.value, uri, attrs, tag.offset), scope
