"""A small on-demand scanner. Classify words as names or atoms in context."""
import json
import re
from dataclasses import dataclass

from .model import VelaError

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

SPACE = re.compile(r"[ \t\r\n]*")
WORD = re.compile(r'[^ \t\r\n{};="]+')
DECODER = json.JSONDecoder()


@dataclass(frozen=True)
class Token:
    kind: str
    value: str
    offset: int

    def error(self, message: str) -> VelaError:
        return VelaError(self.offset, message)

    def check_xml(self) -> None:
        bad = INVALID_XML.search(self.value)
        if bad:
            raise self.error(f"XML 1.0 非法字符 U+{ord(bad[0]):04X}")


class Lexer:
    def __init__(self, source: str):
        self.source = source
        self.pos = int(source.startswith("\ufeff"))

    def peek(self) -> str:
        self.pos = SPACE.match(self.source, self.pos).end()
        return self.source[self.pos:self.pos + 1]

    def take(self) -> Token:
        ch = self.peek()
        start = self.pos
        if not ch:
            return Token("eof", "", start)
        if ch in "{};=":
            self.pos += 1
            return Token(ch, ch, start)
        if ch != '"':
            word = WORD.match(self.source, start)
            self.pos = word.end()
            return Token("word", word[0], start)

        if self.source.startswith('"""', start):
            end = self.source.find('"""', start + 3)
            if end < 0:
                raise VelaError(start, '三引号字符串缺少结束标记 """')
            value = self.source[start + 3:end]
            self.pos = end + 3
        else:
            try:
                value, self.pos = DECODER.raw_decode(self.source, start)
            except json.JSONDecodeError as error:
                raise VelaError(error.pos, f"JSON 字符串无效 ({error.msg})") from None
        return Token("string", value, start)

    def expect(self, symbol: str) -> None:
        token = self.take()
        if token.kind != symbol:
            raise token.error(f"需要 '{symbol}'")

    def string(self) -> Token:
        token = self.take()
        if token.kind != "string":
            raise token.error("需要双引号或三引号字符串")
        return token


def check_name(token: Token) -> None:
    if token.kind != "word" or not QNAME.fullmatch(token.value):
        raise token.error(f"无效的 XML QName {token.value!r}")


def check_value(token: Token) -> None:
    if token.kind != "string" and not (token.kind == "word" and ATOM.fullmatch(token.value)):
        raise token.error("需要属性值或位置参数，含特殊字符的值请用双引号包围")
    token.check_xml()
