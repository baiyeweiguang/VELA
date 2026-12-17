"""A small on-demand scanner. Classify words as names or atoms in context."""

import json
import re
from dataclasses import dataclass

from ..common.errors import VelaError

ATOM = re.compile(r"[-+A-Za-z0-9_./:#%@]+")
# XML 1.0 Fifth Edition, NameStartChar and NameChar (without ':').
START = (
    r"A-Z_a-z\xc0-\xd6\xd8-\xf6\xf8-\u02ff\u0370-\u037d\u037f-\u1fff"
    r"\u200c-\u200d\u2070-\u218f\u2c00-\u2fef\u3001-\ud7ff\uf900-\ufdcf"
    r"\ufdf0-\ufffd\U00010000-\U000effff"
)
REST = START + r".0-9\xb7\u0300-\u036f\u203f-\u2040\-"
NCNAME = f"[{START}][{REST}]*"
QNAME = re.compile(f"{NCNAME}(?::{NCNAME})?")
XML_NAME = re.compile(f"[:{START}][:{REST}]*")
INVALID_XML = re.compile(r"[^\t\n\r\x20-\ud7ff\ue000-\ufffd\U00010000-\U0010ffff]")


DECODER = json.JSONDecoder()


@dataclass(frozen=True)
class Token:
    kind: str
    value: str
    offset: int

    def error(self, message: str, code="E_PARSE") -> VelaError:
        return VelaError(self.offset, message, code)

    def check_xml(self) -> None:
        bad = INVALID_XML.search(self.value)
        if bad:
            raise self.error(f"Invalid XML 1.0 character U+{ord(bad[0]):04X}", "E_XML")


IDENT = re.compile(r"(?:[^\W\d]|\$)[\w$]*")
_DIGITS = r"[0-9](?:_?[0-9])*"
_DECIMAL = rf"(?:{_DIGITS}(?:\.(?:{_DIGITS})?)?|\.{_DIGITS})(?:[Ee][+-]?{_DIGITS})?"
NUMBER = re.compile(
    r"0[xX][0-9a-fA-F](?:_?[0-9a-fA-F])*|0[bB][01](?:_?[01])*|0[oO][0-7](?:_?[0-7])*|"
    + _DECIMAL
)
AUDIO_LITERAL = re.compile(rf"({_DECIMAL})(hz|amp|db)(?![\w$])", re.I)
SPACE = re.compile(r"(?:\s+|//[^\n\r]*|/\*.*?\*/)*", re.S)
OPER = re.compile(
    r"\.\.\.|===|!==|=>|\+\+|--|(?:\*\*|&&|\|\||\?\?|>>>?|<<)=?|[+\-*/%!<>=&|^]=|\?\.(?![0-9])|.",
    re.S,
)
BARE = re.compile(r'[^ \t\r\n{};="]+')
RAW_TEXT_OPEN = re.compile(r"\{(=*)\|")
ESCAPES = {"n": "\n", "r": "\r", "t": "\t", "f": "\f", "b": "\b", "v": "\v", "0": "\0"}


def check_name(token: Token):
    if not QNAME.fullmatch(token.value):
        raise token.error(f"Invalid XML QName {token.value!r}", "E_XML")


def js_chunk(source: str, start: int, quote: str):
    """Decode a JS string or one template chunk. Leave the next expression unread."""
    pos = start + 1
    out = []
    while pos < len(source):
        c = source[pos]
        pos += 1
        if c == quote:
            return "".join(out), pos, False
        if quote == "`" and c == "$" and source.startswith("{", pos):
            return "".join(out), pos + 1, True
        if c in "\r\n":
            if quote != "`":
                raise VelaError(pos - 1, "Unexpected newline in string")
            pos += int(c == "\r" and source.startswith("\n", pos))
            c = "\n"
        if c == "\\":
            if pos == len(source):
                break
            c = source[pos]
            pos += 1
            if c in "\r\n":
                pos += int(c == "\r" and source.startswith("\n", pos))
                continue
            if c == "u" and source.startswith("{", pos):
                digits = re.match(r"\{([0-9a-fA-F]{1,6})\}", source[pos:])
                if not digits or int(digits[1], 16) > 0x10FFFF:
                    raise VelaError(pos, "Invalid Unicode code point")
                c = chr(int(digits[1], 16))
                pos += digits.end()
            elif c in "xu":
                end = pos + (2 if c == "x" else 4)
                if end > len(source) or not re.fullmatch("[0-9a-fA-F]+", source[pos:end]):
                    raise VelaError(pos, "Invalid escape sequence")
                c, pos = chr(int(source[pos:end], 16)), end
            elif c.isdigit() and (c != "0" or source[pos : pos + 1].isdigit()):
                raise VelaError(pos - 1, "Octal escapes are unsupported", "E_UNSUPPORTED")
            else:
                c = ESCAPES.get(c, c)
        out.append(c)
    raise VelaError(start, "Unterminated string")


class Lexer:
    """Two lexical modes with a common source cursor. Record syntax for fmt."""

    def __init__(self, source: str):
        self.source = source
        self.pos = int(source.startswith("\ufeff"))
        self.pieces = []
        self._closers = {}

    def after_group(self):
        """Look past a JS group to distinguish an arrow or assignment pattern.

        Cache nested delimiters to avoid speculative re-parsing of defaults.
        A None marker resumes the text of an interpolated template.
        """
        source = self.source
        pos = self.pos
        stack = []
        pairs = {"(": ")", "[": "]", "{": "}"}
        while self.pos not in self._closers:
            pos = SPACE.match(source, pos).end()
            if pos == len(source):
                return ""
            char = source[pos]
            if char in ('"', "'", "`") or char == "}" and stack and stack[-1] is None:
                if char == "}":
                    stack.pop()
                    char = "`"
                _, pos, more = js_chunk(source, pos, char)
                if more:
                    stack.append(None)
                continue
            if char in pairs:
                stack.append(pos)
            elif char in ")]}":
                start = stack.pop()
                if start is None or pairs[source[start]] != char:
                    return ""
                self._closers[start] = pos + 1
            pos += 1
        end = SPACE.match(source, self._closers[self.pos]).end()
        return source[end : end + 2]

    def skip(self):
        self.pos = SPACE.match(self.source, self.pos).end()
        if self.source.startswith("/*", self.pos):
            raise VelaError(self.pos, "Unterminated block comment")
        return self.pos

    def emit(self, end, role="js"):
        word = self.source[self.pos : end]
        self.pieces.append((word, role))
        self.pos = end
        return word

    def peek(self):
        p = self.skip()
        if p == len(self.source):
            return ""
        return (
            IDENT.match(self.source, p) or NUMBER.match(self.source, p) or OPER.match(self.source, p)
        )[0]

    def take(self, expected=None, role="js"):
        word = self.peek()
        if not word or expected is not None and word != expected:
            raise VelaError(self.pos, f"Expected {expected or 'an expression'}, got {word or 'end of file'}")
        return self.emit(self.pos + len(word), role)

    def accept(self, word, role="js"):
        if self.peek() == word:
            return self.take(word, role)

    def raw_text_block(self) -> Token | None:
        """Read an element's literal body as one token, including its delimiters for fmt."""
        start = self.skip()
        opening = RAW_TEXT_OPEN.match(self.source, start)
        if not opening:
            return None
        closing = "|" + opening[1] + "}"
        end = self.source.find(closing, opening.end())
        if end < 0:
            raise VelaError(start, f"Unterminated raw text block. Missing {closing}")
        self.emit(end + len(closing), "raw_text")
        return Token("string", self.source[opening.end():end], start)

    def xml_token(self, role, pattern=BARE):
        start = self.skip()
        if self.source.startswith('"""', start):
            end = self.source.find('"""', start + 3)
            if end < 0:
                raise VelaError(start, "Unterminated triple-quoted string")
            value = self.emit(end + 3, role)[3:-3]
            return Token("string", value, start)
        if self.source.startswith('"', start):
            try:
                value, end = DECODER.raw_decode(self.source, start)
            except json.JSONDecodeError as error:
                raise VelaError(error.pos, f"Invalid JSON string ({error.msg})") from None
            self.emit(end, role)
            return Token("string", value, start)
        match = pattern.match(self.source, start)
        if not match:
            raise VelaError(start, "Missing name or value")
        return Token("word", self.emit(match.end(), role), start)
