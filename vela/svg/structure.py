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
        raise value.error(f"非法命名空间绑定 {key.value}={uri!r}", "E_NAMESPACE")
    scope[prefix] = uri


def expand(scope: dict[str, str], token: Token, attribute=False) -> tuple[str, str]:
    prefix, sep, local = token.value.partition(":")
    if not sep:
        return ("" if attribute else scope.get("", "")), prefix
    if prefix not in scope:
        raise token.error(f"未声明命名空间前缀 '{prefix}'", "E_NAMESPACE")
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
                raise key.error(f"重复声明 {key.value}", "E_NAMESPACE")
            if not declarations:
                scope = scope.copy()
            declarations.add(key.value)
            bind(scope, key, value)
    if root and tag.value == "svg" and "xmlns" not in declarations:
        scope[""] = SVG
        attrs.append(Attribute("xmlns", SVG, tag.offset, XMLNS))

    uri, local = expand(scope, tag)
    if root and (uri, local) != (SVG, "svg"):
        raise tag.error("根元素必须是 SVG 命名空间中的 svg", "E_XML")
    signature = SIGNATURES.get(local) if uri == SVG else None
    # Named fields retain their first slot, like properties in an object spread.
    # Positional slots are reserved, and different prefixes cannot alias a slot.
    slots = {}
    if args:
        if not signature:
            raise args[0].error(f"{tag.value} 不支持位置参数，请使用具名属性")
        if len(args) > len(signature):
            raise args[len(signature)].error(
                f"{tag.value} 最多接受 {len(signature)} 个位置参数"
                f" ({' '.join(signature)})，实际收到 {len(args)} 个"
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
                    raise key.error(f"属性 {key.value} 与位置参数冲突", "E_DUP_ATTR")
                if attrs[index].name != key.value:
                    raise key.error(f"属性 {key.value} 与 {attrs[index].name} 指向同一 XML 属性", "E_DUP_ATTR")
                attrs[index] = Attribute(key.value, value.value, key.offset, namespace)
                continue
            slots[expanded] = len(attrs)
        attrs.append(Attribute(key.value, value.value, key.offset, namespace))
    return Element(tag.value, uri, attrs, tag.offset), scope
