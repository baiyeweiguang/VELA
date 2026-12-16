"""Syntax-directed whitespace, with string and template tokens kept intact."""

from ..common.errors import VelaError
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
    case_depths = set()
    prev = role = ""
    result = []
    for word, kind in parser.pieces:
        if kind in ("close", "label") and depth in case_depths:
            case_depths.remove(depth)
            depth -= 1
        if kind == "close":
            depth -= 1
        gap = kind == "field" or separated(prev, word)
        if kind in ("value", "chunk") or prev in ("$", "...") and role in ("field", "value"):
            gap = False
        newline = (
            not compact
            and result
            and (role in ("open", "end", "label_end", "close", "raw_text") or kind == "close")
        )
        if role == "close" and (kind == "do_while" or word in ("else", ")", ",", ";", "]", ".")):
            newline = False
        if not compact and (
            kind in ("open", "do_while", "raw_text")
            or word == "else"
            or prev in ("if", "while", "for", "switch", "case", "return", ",", ";")
            or prev == "import" and word == "{"
            or prev == "}" and word == "from"
        ):
            if word != ";":
                gap = True
        if newline:
            result.append("\n" + "  " * depth)
        elif gap and result:
            result.append(" ")
        result.append(word)
        if kind in ("open", "label_end"):
            depth += 1
            if kind == "label_end":
                case_depths.add(depth)
        prev, role = word, kind
    text = "".join(result) + ("" if compact else "\n")
    other = Parser(text)
    other.parse()
    if other.pieces != parser.pieces:
        raise VelaError(0, "Formatting changed token boundaries")
    return text
