"""Iterative VELA parser. Each yield commits one validated boundary to the AST."""
from collections.abc import Iterator

from .lexer import XML_NAME, Lexer, Token, check_name, check_value
from .model import Document, Element, Literal, Step, VelaError
from .references import References
from .structure import element


class Parser:
    def __init__(self, source: str):
        self.lexer = Lexer(source)
        self.document = Document()
        self.references = References()
        self.stack: list[tuple[Element, dict[str, str]]] = []

    def _head(self, tag: Token) -> Step:
        check_name(tag)
        args = []
        named = []
        while True:
            token = self.lexer.take()
            if token.kind in (";", "{"):
                break
            if token.kind in ("eof", "}"):
                raise token.error(f"{tag.value} 节点头缺少 ';' 或 '{{'")
            if self.lexer.peek() == "=":
                check_name(token)
                self.lexer.expect("=")
                value = self.lexer.take()
                check_value(value)
                named.append((token, value))
            else:
                if named:
                    raise token.error("具名属性之后不能出现位置参数，请检查是否漏写 ';'")
                check_value(token)
                args.append(token)

        scope = self.stack[-1][1] if self.stack else None
        node, scope = element(tag, args, named, scope)
        self._append(node)
        self.references.register(node)
        if token.kind == "{":
            self.stack.append((node, scope))
            return Step("open", tag.value, tag.offset)
        return Step("leaf", tag.value, tag.offset)

    def _literal(self, token: Token) -> Literal:
        if token.kind == "string":
            kind = "text"
        elif token.value in ("!comment", "!pi", "!cdata", "!raw-svg"):
            kind = token.value[1:]
        else:
            raise token.error(f"未知指令 {token.value!r}")
        target = ""
        if kind == "pi":
            name = self.lexer.take()
            target = name.value
            if name.kind != "word" or not XML_NAME.fullmatch(target) or target.lower() == "xml":
                raise name.error("无效的 XML 处理指令目标")
        data = token if kind == "text" else self.lexer.string()
        self.lexer.expect(";")
        value = data.value
        if kind != "raw-svg":
            data.check_xml()
        if kind in ("comment", "pi", "cdata") and "\r" in value:
            raise data.error(f"!{kind} 不允许回车符 CR")
        if kind == "comment" and ("--" in value or value.endswith("-")):
            raise data.error("XML 注释不能含 '--' 或以 '-' 结尾")
        if kind == "pi" and "?>" in value:
            raise data.error("处理指令不能含 '?>'")
        if kind == "cdata" and "]]>" in value:
            raise data.error("CDATA 不能含 ']]>'")
        return Literal(kind, value, token.offset, target)

    def _append(self, node: Element | Literal) -> None:
        if self.stack:
            self.stack[-1][0].children.append(node)
        else:
            self.document.nodes.append(node)

    def steps(self, *, snapshot: bool = False) -> Iterator[Step]:
        """Consume once. Snapshot mode permits EOF between nodes in an open block."""
        lexer = self.lexer
        version = lexer.take()
        if version.value != "!vela" or version.kind != "word":
            raise version.error("文档必须以 !vela 0.1; 开始")
        number = lexer.take()
        if number.kind != "word" or number.value != "0.1":
            raise number.error("仅支持 VELA 0.1")
        lexer.expect(";")

        has_root = False
        raw = False
        while lexer.peek():
            token = lexer.take()
            if raw or (token.value == "!raw-svg" and token.kind == "word" and self.document.nodes):
                raise token.error("!raw-svg 必须是版本头后的唯一内容")
            if token.kind == "}":
                if not self.stack:
                    raise token.error("多余的 '}'")
                node, _ = self.stack.pop()
                self.references.close(node)
                yield Step("close", node.name, token.offset)
            elif token.kind == "string" or token.value.startswith("!"):
                literal = self._literal(token)
                if not self.stack and literal.kind in ("text", "cdata"):
                    raise token.error("根元素外不允许文本或 CDATA")
                raw = literal.kind == "raw-svg"
                self._append(literal)
                yield Step(literal.kind, literal.target, token.offset)
            else:
                if not self.stack and has_root:
                    raise token.error("根元素之后只能出现 !comment 或 !pi")
                step = self._head(token)
                has_root = True
                yield step

        if not has_root and not raw:
            raise VelaError(lexer.pos, "缺少 svg 根元素")
        if self.stack and not snapshot:
            node = self.stack[-1][0]
            raise VelaError(lexer.pos, f"文档结束时 {node.name} 仍缺少 '}}'")
        yield Step("snapshot" if self.stack else "document", "", lexer.pos)

    def parse(self, *, snapshot: bool = False) -> Document:
        for _ in self.steps(snapshot=snapshot):
            pass
        return self.document


def parse(source: str, *, snapshot: bool = False) -> Document:
    return Parser(source).parse(snapshot=snapshot)
