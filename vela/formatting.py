"""Syntax-directed whitespace, with string and template tokens kept intact."""

from .model import VelaError
from .parser import Parser


def separated(a, b):
    if not a or not b:
        return False
    end, start = a[-1], b[0]
    return (
        (end.isalnum() or end in "_$")
        and (start.isalnum() or start in "_$")
        or end + start in ("++", "--", "**", "//", "/*", "==", "=>", "&&", "||", "!=", ">=", "<=")
        or end.isdigit()
        and start == "."
        or end == "."
        and start.isdigit()
    )


def format_source(source, compact=False):
    parser = Parser(source)
    parser.parse()
    depth = 0
    prev = role = ""
    result = []
    for word, kind in parser.pieces:
        if kind == "close":
            depth -= 1
        gap = kind == "field" or separated(prev, word)
        if kind in ("value", "chunk") or prev in ("$", "...") and role in ("field", "value"):
            gap = False
        newline = not compact and result and (role in ("open", "end", "close") or kind == "close")
        if role == "close" and (word == "else" or word in (")", ",", ";", "]", ".")):
            newline = False
        if not compact and (
            kind == "open" or word == "else" or prev in ("if", "while", "for", "return", ",", ";")
        ):
            if word != ";":
                gap = True
        if newline:
            result.append("\n" + "  " * depth)
        elif gap and result:
            result.append(" ")
        result.append(word)
        if kind == "open":
            depth += 1
        prev, role = word, kind
    text = "".join(result) + ("" if compact else "\n")
    other = Parser(text)
    other.parse()
    if other.pieces != parser.pieces:
        raise VelaError(0, "格式化改变了词法边界")
    return text
