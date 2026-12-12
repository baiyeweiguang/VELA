"""Recursive descent for visual statements, Pratt parser for computation."""

from __future__ import annotations

import re
from dataclasses import dataclass, field

from .lexer import (
    ATOM,
    IDENT,
    NUMBER,
    QNAME,
    SPACE,
    XML_NAME,
    Lexer,
    check_name,
    js_chunk,
)
from .model import VelaError

ASSIGN = {"=", "+=", "-=", "*=", "/="}
PRECEDENCE = {
    op: i
    for i, group in enumerate(
        [
            ASSIGN,
            {"?"},
            {"||"},
            {"&&"},
            {"===", "!=="},
            {"<", "<=", ">", ">="},
            {"+", "-"},
            {"*", "/", "%"},
            {"**"},
        ],
        1,
    )
    for op in group
}
RESERVED = set(
    """const let function macro if else while for return break continue true false null
    var class new import export with try catch finally throw switch case default do debugger
    delete typeof instanceof in void this super yield await async extends static""".split()
)
BANNED = {"==", "!=", "&", "|", "^", "~", "?."}
DIRECTIVE = re.compile(r"![\w-]+")


@dataclass(frozen=True)
class Expr:
    kind: str
    at: int
    args: tuple = ()


@dataclass
class Block:
    code: list[Expr] = field(default_factory=list)
    bindings: dict[str, Expr] = field(default_factory=dict)


class Parser(Lexer):
    context = "top"
    loops = 0

    def parse(self):
        try:
            if self.peek() != "!" or not self.source.startswith("!vela", self.pos):
                raise VelaError(self.pos, "需要 !vela 0.2;", "E_VERSION")
            self.emit(self.pos + 5, "tag")
            end = self.pos
            if self.skip() == end or self.peek() != "0.2":
                raise VelaError(self.pos, "仅支持 !vela 0.2;", "E_VERSION")
            self.take("0.2", "field")
            self.take(";", "end")
            if self.source.startswith("!raw-svg", self.skip()):
                p = self.pos
                self.emit(p + 8, "tag")
                data = self.xml_token("field")
                if data.kind != "string":
                    raise data.error("!raw-svg 需要字符串")
                self.take(";", "end")
                if self.peek():
                    raise VelaError(self.pos, "!raw-svg 只能独立使用")
                return Block([Expr("raw", p, (data.value,))])
            return self.block(top=True)
        except RecursionError:
            raise VelaError(self.pos, "语法嵌套超出限制", "E_BUDGET") from None

    def identifier(self):
        name = self.peek()
        if not IDENT.fullmatch(name) or name in RESERVED:
            raise VelaError(self.pos, f"需要标识符，读到 {name!r}", "E_UNSUPPORTED")
        return self.take()

    def block(self, top=False, params=()):
        if not top:
            self.take("{", "open")
        block = Block()
        while (word := self.peek()) and (top or word != "}"):
            stmt = self.statement()
            if stmt.kind in ("let", "const", "function", "macro"):
                name = stmt.args[0]
                if name in block.bindings or name in params:
                    raise VelaError(stmt.at, f"重复声明 {name}", "E_NAME")
                block.bindings[name] = stmt
            block.code.append(stmt)
        if not top:
            self.take("}", "close")
        return block

    def statement(self):
        word = self.peek()
        at = self.pos
        xml_name = QNAME.match(self.source, at)
        if self.context != "function" and word in RESERVED and xml_name and word != xml_name[0]:
            return self.element(at)
        if word in ("function", "macro"):
            if word == "macro" and self.context == "function":
                raise VelaError(at, "计算函数内不能声明宏", "E_MACRO_CONTEXT")
            self.take()
            name = self.identifier()
            params = self.parameters()
            body = self.callable_body(params, word)
            self.accept(";", "end")
            return Expr(word, at, (name, params, body))
        if word in ("let", "const"):
            node = self.variable()
        elif word == "{":
            return Expr("block", at, (self.block(),))
        elif word == "if":
            self.take()
            cond = self.parenthesized()
            yes = self.block()
            no = None
            if self.accept("else"):
                no = Block([self.statement()]) if self.peek() == "if" else self.block()
            return Expr("if", at, (cond, yes, no))
        elif word in ("for", "while"):
            return self.loop(at)
        elif word in ("break", "continue", "return"):
            if word == "return" and self.context == "top" or word != "return" and not self.loops:
                raise VelaError(at, f"{word} 不在允许的控制流内", "E_CONTROL_FLOW")
            self.take()
            end = self.pos
            args = ()
            if word == "return" and self.peek() != ";":
                if self.context == "macro":
                    raise VelaError(at, "宏不能返回数据", "E_MACRO_CONTEXT")
                if re.search(r"[\r\n]", self.source[end : self.pos]):
                    raise VelaError(at, "返回表达式需从同一行开始")
                args = (self.expr(),)
            node = Expr(word, at, args)
        elif self.context != "function" and word == "!" and DIRECTIVE.match(self.source, at):
            directive = self.xml_token("tag", DIRECTIVE)
            kind = directive.value[1:]
            if kind not in ("text", "comment", "cdata", "pi"):
                raise directive.error(f"未知或位置错误的指令 {directive.value}")
            target = ""
            if kind == "pi":
                t = self.xml_token("field")
                target = t.value
                if not XML_NAME.fullmatch(target) or target.lower() == "xml":
                    raise t.error("无效的 PI 目标", "E_XML")
            node = Expr("literal", at, (kind, target, self.value("field")))
        elif self.context != "function" and not self.computation(word):
            return self.element(at)
        else:
            node = Expr("expr", at, (self.expr(),))
        self.take(";", "end")
        return node

    def computation(self, word):
        if word in ("(", "++", "--", "[", "!"):
            return True
        # Keep XML names with dots or dashes intact, including names like "if-x".
        if not IDENT.fullmatch(word):
            return False
        match = QNAME.match(self.source, self.pos)
        end = match.end() if match else self.pos + len(word)
        cursor = SPACE.match(self.source, end).end()
        marker = self.source[cursor : cursor + 3]
        return (
            marker.startswith(("(", "[", "++", "--", "=", "+=", "-=", "*=", "/="))
            or bool(re.match(r"\.\s*[A-Za-z_$]", marker))
            or self.source.startswith("--", self.pos + len(word))
            or bool(match and match[0].endswith("--"))
        )

    def variable(self, allow_of=False):
        at = self.skip()
        kind = self.take()
        name = self.identifier()
        init = None
        if self.accept("="):
            init = self.expr()
        elif kind == "const" and not (allow_of and self.peek() == "of"):
            raise VelaError(at, "const 必须初始化")
        return Expr(kind, at, (name, init))

    def loop(self, at):
        word = self.take()
        self.take("(")
        init = cond = update = None
        if word == "while":
            cond = self.expr()
        else:
            if self.peek() in ("let", "const"):
                init = self.variable(allow_of=True)
            elif self.peek() != ";":
                init = Expr("expr", self.pos, (self.expr(),))
            if self.accept("of"):
                if not init or init.kind == "expr" or init.args[1]:
                    raise VelaError(at, "for/of 需要未初始化的 let 或 const")
                word = "of"
                cond = self.expr()
            else:
                self.take(";")
                if self.peek() != ";":
                    cond = self.expr()
                self.take(";")
                if self.peek() != ")":
                    update = self.expr()
        self.take(")")
        self.loops += 1
        body = self.block()
        self.loops -= 1
        return Expr("loop", at, (word, init, cond, update, body))

    def insert(self, role, sigil):
        at = self.pos
        self.emit(at + len(sigil), role)
        if self.source[self.pos : self.pos + 1].isspace():
            raise VelaError(self.pos, "插入标记后需要紧接名称或括号")
        if self.source.startswith("(", self.pos):
            result = self.parenthesized()
        else:
            result = Expr("id", self.pos, (self.identifier(),))
        if self.source[self.pos : self.pos + 1] not in " \t\r\n;{}" and not self.source.startswith(
            ("//", "/*"), self.pos
        ):
            raise VelaError(self.pos, "计算插入须占据完整值")
        return result

    def value(self, role="value"):
        if self.source.startswith("$", self.skip()):
            return self.insert(role, "$")
        token = self.xml_token(role)
        if token.kind == "word" and not ATOM.fullmatch(token.value):
            raise token.error("含特殊字符的值请用双引号包围")
        return Expr("str", token.offset, (token.value,))

    def element(self, at):
        tag = self.xml_token("tag", QNAME)
        check_name(tag)
        if tag.kind == "word" and tag.value in RESERVED:
            raise tag.error(f"不支持语句 {tag.value}，同名 XML 元素请用引号", "E_UNSUPPORTED")
        fields = []
        named = False
        while self.peek() not in (";", "{"):
            if not self.peek() or self.peek() == "}":
                raise VelaError(self.pos, "节点头缺少 ; 或 {")
            if self.source.startswith("...", self.pos):
                fields.append(("spread", None, self.insert("field", "...")))
                named = True
                continue
            if self.source[self.pos] == "$":
                value = self.value("field")
            else:
                t = self.xml_token("field")
                if self.accept("=", "eq"):
                    check_name(t)
                    fields.append(("named", t, self.value()))
                    named = True
                    continue
                if t.kind == "word" and not ATOM.fullmatch(t.value):
                    raise t.error("位置参数需要原子或字符串")
                value = Expr("str", t.offset, (t.value,))
            if named:
                raise VelaError(value.at, "位置参数必须在具名属性前")
            fields.append(("arg", None, value))
        children = None if self.accept(";", "end") else self.block()
        return Expr("element", at, (tag, fields, children))

    def parenthesized(self):
        self.take("(")
        result = self.expr()
        self.take(")")
        return result

    def parameters(self):
        self.take("(")
        names = []
        while self.peek() != ")":
            name = self.identifier()
            if name in names:
                raise VelaError(self.pos, f"重复参数 {name}", "E_NAME")
            names.append(name)
            if not self.accept(","):
                break
        self.take(")")
        return names

    def callable_body(self, params, kind="function"):
        saved = self.context, self.loops
        self.context, self.loops = kind, 0
        body = self.block(params=params)
        self.context, self.loops = saved
        return body

    def arrow(self, at, params):
        self.take("=>")
        body = self.callable_body(params) if self.peek() == "{" else self.expr()
        return Expr("lambda", at, ("", params, body))

    def expr(self, minimum=1):
        left = self.prefix()
        while True:
            op = self.peek()
            p = self.pos
            if op in BANNED:
                raise VelaError(p, f"不支持运算符 {op}", "E_UNSUPPORTED")
            if op == "(":
                self.take()
                args = []
                while self.peek() != ")":
                    args.append(self.expr())
                    if not self.accept(","):
                        break
                self.take(")")
                left = Expr("call", p, (left, args))
            elif op == ".":
                self.take()
                if not IDENT.fullmatch(self.peek()):
                    raise VelaError(self.pos, "需要字段名")
                left = Expr("get", p, (left, Expr("str", self.pos, (self.take(),))))
            elif op == "[":
                left = Expr("get", p, (left, self.subscript()))
            elif op in ("++", "--"):
                self.take()
                self.target(left)
                left = Expr("update", p, (op, left, False))
            elif PRECEDENCE.get(op, 0) >= minimum:
                self.take()
                if op == "?":
                    yes = self.expr()
                    self.take(":")
                    left = Expr("choose", p, (left, yes, self.expr()))
                    continue
                if op in ASSIGN:
                    self.target(left)
                if op == "**" and left.kind == "unary":
                    raise VelaError(p, "幂的左侧一元表达式需要括号")
                right = self.expr(PRECEDENCE[op] + int(op not in ASSIGN and op != "**"))
                left = Expr("assign" if op in ASSIGN else "binary", p, (op, left, right))
            else:
                return left

    def target(self, node):
        if node.kind not in ("id", "get"):
            raise VelaError(node.at, "无效赋值目标", "E_UNSUPPORTED")

    def subscript(self):
        self.take("[")
        expr = self.expr()
        self.take("]")
        return expr

    def prefix(self):
        word = self.peek()
        at = self.pos
        if word in ("+", "-", "!", "++", "--"):
            self.take()
            arg = self.expr(10)
            if len(word) == 2:
                self.target(arg)
                return Expr("update", at, (word, arg, True))
            return Expr("unary", at, (word, arg))
        if word == "(":
            # Only a list of plain parameter names can precede =>.
            mark = len(self.pieces)
            try:
                params = self.parameters()
            except VelaError as error:
                if error.code == "E_NAME":
                    raise
            else:
                if self.peek() == "=>":
                    return self.arrow(at, params)
            self.pos = at
            del self.pieces[mark:]
            return Expr("group", at, (self.parenthesized(),))
        if word == "function":
            self.take()
            name = "" if self.peek() == "(" else self.identifier()
            params = self.parameters()
            return Expr("lambda", at, (name, params, self.callable_body(params)))
        if word in ('"', "'", "`"):
            parts = []
            while True:
                text, end, more = js_chunk(self.source, self.pos, word)
                self.emit(end, "chunk" if parts else "js")
                parts.append(text)
                if not more:
                    break
                parts.append(self.expr())
                if self.peek() != "}":
                    raise VelaError(self.pos, "模板插值缺少 }")
            return Expr("template", at, (parts,)) if len(parts) > 1 else Expr("str", at, (text,))
        if word in ("[", "{"):
            return self.collection(at, word)
        if NUMBER.fullmatch(word):
            return Expr("const", at, (float(self.take()),))
        if word in ("null", "true", "false"):
            return Expr("const", at, ({"true": True, "false": False, "null": None}[self.take()],))
        name = self.identifier()
        if self.peek() == "=>":
            return self.arrow(at, [name])
        return Expr("id", at, (name,))

    def collection(self, at, word):
        self.take()
        obj = word == "{"
        end = "}" if obj else "]"
        items = []
        while self.peek() != end:
            if self.accept("..."):
                items.append(("spread", None, self.expr()))
            elif obj:
                key = self.peek()
                start = self.pos
                if key in ('"', "'"):
                    key = self.prefix().args[0]
                elif IDENT.fullmatch(key):
                    self.take()
                else:
                    raise VelaError(start, "对象需要数据字段", "E_UNSUPPORTED")
                if key == "__proto__":
                    raise VelaError(start, "不支持原型操作", "E_UNSUPPORTED")
                if self.accept(":"):
                    value = self.expr()
                elif IDENT.fullmatch(key) and self.source[start] not in ('"', "'"):
                    value = Expr("id", start, (key,))
                else:
                    raise VelaError(self.pos, "对象字段缺少值")
                items.append(("field", key, value))
            else:
                if self.peek() == ",":
                    raise VelaError(self.pos, "不支持稀疏数组", "E_UNSUPPORTED")
                items.append(("item", None, self.expr()))
            if not self.accept(","):
                break
        self.take(end)
        return Expr("object" if obj else "array", at, (items,))
