"""Expose the native parser's syntax tree as inspectable Python records."""

from __future__ import annotations

import json
from dataclasses import dataclass, field

from .. import _core
from .._binding import invoke

VERSION = _core.VERSION


@dataclass(frozen=True)
class Expr:
    kind: str
    at: int
    args: tuple = ()


@dataclass(frozen=True)
class Import:
    path: str
    at: int
    names: tuple[tuple[str, str, int], ...]  # exported name, local name, position


def binding_names(pattern):
    if pattern.kind in ("let", "const"):
        for target, _ in pattern.args:
            yield from binding_names(target)
    elif pattern.kind == "id":
        yield pattern.args[0]
    elif pattern.kind in ("default", "rest"):
        yield from binding_names(pattern.args[0])
    elif pattern.kind == "p_array":
        for item in pattern.args[0]:
            if item is not None:
                yield from binding_names(item)
    elif pattern.kind == "p_object":
        for _, item in pattern.args[0]:
            yield from binding_names(item)


@dataclass
class Block:
    code: list[Expr] = field(default_factory=list)
    bindings: dict[str, Expr] = field(default_factory=dict)


@dataclass(frozen=True)
class Token:
    kind: str
    value: str
    offset: int


def _field(data):
    tag, value = next(iter(data.items()))
    if tag == "Named":
        name, at, expr = value
        return "named", Token("word", name, at), _expression(expr)
    return ("spread" if tag == "Spread" else "arg"), None, _expression(value)


def _value(value):
    if isinstance(value, list):
        return tuple(map(_value, value))
    if isinstance(value, dict):
        if "code" in value:
            return _block(value)
        if "at" in value:
            return _expression(value)
        return {key: _value(v) for key, v in value.items()}
    return value


def _expression(data):
    at = data["at"]
    kind = data["kind"]
    if isinstance(kind, str):
        return Expr("const", at, (None,)) if kind == "Null" else Expr(kind.lower(), at)
    tag, value = next(iter(kind.items()))
    if tag in ("Element", "Setting"):
        name, fields, children = value
        return Expr(tag.lower(), at, (Token("word", name, at), tuple(map(_field, fields)), _value(children)))
    if tag == "Declare":
        return Expr("let" if value["mutable"] else "const", at, _value(value["bindings"]))
    if tag == "Function":
        return Expr("macro" if value["is_macro"] else "function", at,
                    (value["name"], _value(value["params"]), _value(value["body"])))
    if tag in ("Num", "Bool"):
        return Expr("const", at, (value,))
    if tag == "Units":
        raw = b"".join(unit.to_bytes(2, "little") for unit in value)
        return Expr("str", at, (raw.decode("utf-16-le", "surrogatepass"),))
    if tag in ("ArrayPattern", "ObjectPattern"):
        return Expr("p_array" if tag == "ArrayPattern" else "p_object", at, (_value(value),))
    args = _value(value)
    if not isinstance(args, tuple) or tag in ("Array", "Object", "Template"):
        args = (args,)
    return Expr(tag.lower(), at, args)


def _block(data, block=None):
    if block is None:
        block = Block()
    for item in data["code"]:
        expr = _expression(item)
        block.code.append(expr)
        if expr.kind in ("function", "macro"):
            block.bindings[expr.args[0]] = expr
        elif expr.kind in ("const", "let"):
            block.bindings.update((name, expr) for name in binding_names(expr))
    return block


class Parser:
    def __init__(self, source):
        self.source = source
        self.version = VERSION
        self.imports = []
        self.exports = set()

    def parse(self):
        # Allocate block references as the JSON decoder sees them. Populating
        # each block later avoids any dependence on Python's recursion limit.
        blocks = {0: Block()}

        def resolve(obj):
            if "block_index" in obj:
                return blocks.setdefault(obj["block_index"], Block())
            return obj

        tree = json.loads(invoke(_core.parse_source, self.source), object_hook=resolve)
        self.version = tree["version"]
        self.contracts = tree["contracts"]
        self.imports = [Import(d["path"], d["at"], tuple(map(tuple, d["names"]))) for d in tree["imports"]]
        self.exports = set(tree["exports"])
        for index, code in enumerate(tree["blocks"]):
            _block({"code": code}, blocks[index])
        return blocks[0]
