"""Iterative descent for visual statements, Pratt parser for computation."""

from __future__ import annotations

import math
import re
from dataclasses import dataclass, field

from ..common.errors import VelaError
from ..vm.values import decimal, normalize, number, power
from .lexer import (
    ATOM,
    AUDIO_LITERAL,
    IDENT,
    NUMBER,
    QNAME,
    SPACE,
    XML_NAME,
    Lexer,
    check_name,
    js_chunk,
)

VERSION = "0.6"
VERSION_NUMBER = re.compile(r"[0-9]+\.[0-9]+")

ASSIGN = {
    "=",
    "+=",
    "-=",
    "*=",
    "/=",
    "%=",
    "**=",
    "&=",
    "^=",
    "|=",
    "<<=",
    ">>=",
    ">>>=",
    "??=",
    "&&=",
    "||=",
}
PRECEDENCE = {
    op: i
    for i, group in enumerate(
        [
            ASSIGN,
            {"?"},
            {"||", "??"},
            {"&&"},
            {"|"},
            {"^"},
            {"&"},
            {"===", "!=="},
            {"<", "<=", ">", ">="},
            {"<<", ">>", ">>>"},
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
BANNED = {"==", "!="}
DIRECTIVE = re.compile(r"![\w-]+")
SEED_DIRECTIVE = re.compile(r"!seed(?=\s|;|//|/\*|$)")


def is_identifier(word):
    return word not in RESERVED and IDENT.fullmatch(word) is not None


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

    def append(self, stmt, params=()):
        names = ()
        if stmt.kind in ("let", "const"):
            names = binding_names(stmt)
        elif stmt.kind in ("function", "macro"):
            names = (stmt.args[0],)
        for name in names:
            if name in self.bindings or name in params:
                raise VelaError(stmt.at, f"Duplicate declaration of {name}", "E_NAME")
            self.bindings[name] = stmt
        self.code.append(stmt)


def run_blocks(root):
    """Drive suspended parser or interpreter blocks without nesting Python calls.

    Use `yield` to push a nested block, and `yield from` only for helpers within
    one level. Returning a value resumes the parent. Throwing errors and jumps
    back into the parent preserves its exception handlers and cleanup.
    """
    stack = [root]
    result = error = None
    while stack:
        current = stack[-1]
        try:
            child = current.throw(error) if error is not None else current.send(result)
        except StopIteration as done:
            stack.pop()
            result, error = done.value, None
        except BaseException as exc:
            stack.pop()
            if not stack:
                raise
            error = exc
        else:
            stack.append(child)
            result = error = None
    return result


class Parser(Lexer):
    context = "top"
    loops = 0
    switches = 0

    def parse(self):
        self.imports: list[Import] = []
        self.exports: set[str] = set()
        try:
            if self.peek() != "!" or not self.source.startswith("!vela", self.pos):
                raise VelaError(self.pos, f"Expected version header !vela {VERSION};", "E_VERSION")
            self.emit(self.pos + 5, "tag")
            end = self.pos
            if self.skip() == end or not VERSION_NUMBER.fullmatch(self.peek()):
                raise VelaError(self.pos, f"Use two integers separated by a dot for the version, e.g. {VERSION}", "E_VERSION")
            self.version = self.take(role="field")
            self.take(";", "end")
            if self.source.startswith("!raw-svg", self.skip()):
                p = self.pos
                self.emit(p + 8, "tag")
                data = self.xml_token("field")
                if data.kind != "string":
                    raise data.error("!raw-svg expects a string")
                self.take(";", "end")
                if self.peek():
                    raise VelaError(self.pos, "!raw-svg must be the only statement")
                return Block([Expr("raw", p, (data.value,))])
            return run_blocks(self.block(top=True))
        except RecursionError:
            raise VelaError(self.pos, "Syntax nesting limit exceeded", "E_BUDGET") from None

    def identifier(self):
        name = self.peek()
        if not is_identifier(name):
            raise VelaError(self.pos, f"Expected an identifier, got {name!r}", "E_UNSUPPORTED")
        return self.take()

    def import_statement(self, locals_):
        self.take("import")
        if not self.accept("{"):
            raise VelaError(self.pos, "Expected import { name } from file;", "E_IMPORT")
        names = []
        while self.peek() != "}":
            at = self.skip()
            remote = self.identifier()
            local = self.identifier() if self.accept("as") else remote
            if local in locals_:
                raise VelaError(at, f"Duplicate import binding {local}", "E_NAME")
            locals_.add(local)
            names.append((remote, local, at))
            if not self.accept(","):
                break
        self.take("}")
        self.take("from")
        spec = self.peek()
        at = self.pos
        if spec in ('"', "'"):
            path, end, _ = js_chunk(self.source, at, spec)
            if "\\" in self.source[at:end]:
                raise VelaError(at, "Separate module path components with /. Escape sequences are unsupported", "E_IMPORT")
            self.emit(end, "field")
        elif is_identifier(spec):
            # Keep the original token for fmt and resolve both forms identically.
            path = f"./{self.take(role='field')}.vela"
            if self.peek() != ";":
                raise VelaError(
                    self.pos, 'Expected a semicolon after the module name. Quote paths as "./audio/music.vela"', "E_IMPORT"
                )
        else:
            raise VelaError(at, 'Expected a module name or relative path such as music or "./music.vela"', "E_IMPORT")
        self.take(";", "end")
        if not names and not path.startswith("std:"):
            raise VelaError(at, "File imports must specify at least one name", "E_IMPORT")
        self.imports.append(Import(path, at, tuple(names)))

    def block(self, top=False, params=()):
        if not top:
            self.take("{", "open")
        else:
            params = set()
        block = Block()
        while (word := self.peek()) and (top or word != "}"):
            exporting = False
            if word in ("import", "export") and QNAME.match(self.source, self.pos)[0] == word:
                if not top:
                    raise VelaError(self.pos, f"{word} is only allowed at file scope", "E_IMPORT")
                if word == "import":
                    if block.code:
                        raise VelaError(self.pos, "Place imports before declarations and executable statements", "E_IMPORT")
                    self.import_statement(params)
                    continue
                self.take("export")
                if self.peek() not in ("const", "function", "macro"):
                    raise VelaError(self.pos, "Only const, function and macro declarations can be exported", "E_EXPORT")
                exporting = True
            stmt = yield from self.statement()
            block.append(stmt, params)
            if exporting:
                if stmt.kind == "const":
                    self.exports.update(binding_names(stmt))
                elif stmt.kind in ("function", "macro"):
                    self.exports.add(stmt.args[0])
                else:
                    raise VelaError(stmt.at, "Invalid export declaration", "E_EXPORT")
        if not top:
            self.take("}", "close")
        return block

    def statement(self):
        word = self.peek()
        at = self.pos
        xml_name = QNAME.match(self.source, at)
        if self.context != "function" and word in RESERVED and xml_name and word != xml_name[0]:
            return (yield from self.element(at))
        if word in ("function", "macro"):
            if word == "macro" and self.context == "function":
                raise VelaError(at, "Cannot declare a macro inside a computation function", "E_MACRO_CONTEXT")
            self.take()
            name = self.identifier()
            params = self.parameters()
            body = yield from self.callable_body(params, word)
            self.accept(";", "end")
            return Expr(word, at, (name, params, body))
        if word in ("let", "const"):
            node = self.variable()
        elif word == "!" and SEED_DIRECTIVE.match(self.source, at):
            self.xml_token("tag", SEED_DIRECTIVE)
            token = self.peek()
            if token == ";":
                node = Expr("seed", at)
            elif token.startswith("$"):
                node = Expr("seed", at, (self.insert("field", "$"),))
            elif NUMBER.fullmatch(token):
                pos = self.pos
                value = number(self.take(role="field").replace("_", ""))
                node = Expr("seed", at, (Expr("const", pos, (value,)),))
            else:
                raise VelaError(self.pos, "Expected a nonnegative integer, $name, $(expr) or a semicolon after !seed")
        elif word == "{":
            body = yield self.block()
            return Expr("block", at, (body,))
        elif word == "if":
            self.take()
            cond = self.parenthesized()
            yes = yield self.block()
            no = None
            if self.accept("else"):
                if self.peek() == "if":
                    branch = yield self.statement()
                    no = Block([branch])
                else:
                    no = yield self.block()
            return Expr("if", at, (cond, yes, no))
        elif word in ("for", "while", "do"):
            return (yield from self.loop(at))
        elif word == "switch":
            return (yield self.switch(at))
        elif word in ("break", "continue", "return"):
            if (
                word == "return"
                and self.context == "top"
                or word == "continue"
                and not self.loops
                or word == "break"
                and not (self.loops or self.switches)
            ):
                raise VelaError(at, f"{word} is outside a valid control flow context", "E_CONTROL_FLOW")
            self.take()
            end = self.pos
            args = ()
            if word == "return" and self.peek() != ";":
                if self.context == "macro":
                    raise VelaError(at, "Macros cannot return values", "E_MACRO_CONTEXT")
                if re.search(r"[\r\n]", self.source[end : self.pos]):
                    raise VelaError(at, "A return expression must start on the same line as return")
                args = (self.expr(),)
            node = Expr(word, at, args)
        elif self.context != "function" and word == "!" and DIRECTIVE.match(self.source, at):
            directive = self.xml_token("tag", DIRECTIVE)
            kind = directive.value[1:]
            if kind in ("space3d", "camera", "intrinsic", "light", "orbit", "timeline", "sound"):
                fields = self.fields()
                if kind == "space3d":
                    body = yield self.block()
                    return Expr("space", at, (fields, body))
                if kind == "timeline":
                    body = yield self.block()
                    return Expr("setting", at, (directive, fields, body))
                self.take(";", "end")
                return Expr("setting", at, (directive, fields))
            if kind not in ("text", "comment", "cdata", "pi"):
                raise directive.error(f"Unknown or misplaced directive {directive.value}")
            target = ""
            if kind == "pi":
                t = self.xml_token("field")
                target = t.value
                if not XML_NAME.fullmatch(target) or target.lower() == "xml":
                    raise t.error("Invalid processing instruction target", "E_XML")
            node = Expr("literal", at, (kind, target, self.value("field")))
        elif self.context != "function" and not self.computation(word):
            return (yield from self.element(at))
        else:
            node = Expr("expr", at, (self.expr(),))
        self.take(";", "end")
        return node

    def computation(self, word):
        if word in ("(", "++", "--", "[", "!", "new", "typeof", "true", "false", "null", "'", "`"):
            return True
        # Keep XML names with dots or dashes intact, including names like "if-x".
        if not IDENT.fullmatch(word):
            return False
        match = QNAME.match(self.source, self.pos)
        end = match.end() if match else self.pos + len(word)
        cursor = SPACE.match(self.source, end).end()
        marker = self.source[cursor : cursor + 4]
        return (
            marker.startswith(("(", "[", "++", "--", "?.", *ASSIGN))
            or bool(re.match(r"\.\s*[A-Za-z_$]", marker))
            or self.source.startswith("--", self.pos + len(word))
            or bool(match and match[0].endswith("--"))
        )

    def variable(self, allow_of=False):
        at = self.skip()
        kind = self.take()
        declarations = []
        while True:
            pattern = self.pattern()
            init = None
            if self.accept("="):
                init = self.expr()
            elif (kind == "const" or pattern.kind != "id") and not (allow_of and self.peek() == "of"):
                raise VelaError(pattern.at, "const and destructuring declarations require initializers")
            declarations.append((pattern, init))
            if not self.accept(","):
                break
            if self.peek() in (";", ")", ""):
                raise VelaError(self.pos, "Expected a binding after the comma")
        stmt = Expr(kind, at, tuple(declarations))
        if allow_of:
            names = list(binding_names(stmt))
            if len(set(names)) != len(names):
                raise VelaError(at, "Duplicate declaration in loop", "E_NAME")
        return stmt

    def switch(self, at):
        self.take()
        value = self.parenthesized()
        self.take("{", "open")
        body = Block()
        cases = []
        self.switches += 1
        while self.peek() != "}":
            if self.accept("case", "label"):
                test = self.expr()
            elif self.accept("default", "label"):
                if any(test is None for test, _ in cases):
                    raise VelaError(self.pos, "A switch can have only one default clause")
                test = None
            else:
                raise VelaError(self.pos, "Expected case or default in switch")
            self.take(":", "label_end")
            cases.append((test, len(body.code)))
            while self.peek() not in ("case", "default", "}", ""):
                stmt = yield from self.statement()
                body.append(stmt)
        self.take("}", "close")
        self.switches -= 1
        return Expr("switch", at, (value, cases, body))

    def loop(self, at):
        word = self.take()
        if word == "do":
            self.loops += 1
            body = yield self.block()
            self.loops -= 1
            self.take("while", "do_while")
            cond = self.parenthesized()
            self.take(";", "end")
            return Expr("loop", at, (word, None, cond, None, body))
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
                if not init or init.kind == "expr" or len(init.args) != 1 or init.args[0][1]:
                    raise VelaError(at, "A for...of loop requires a single let or const binding without an initializer")
                word = "of"
                cond = self.expr()
            else:
                self.take(";")
                if self.peek() != ";":
                    cond = self.expr()
                self.take(";")
                if self.peek() != ")":
                    update = [self.expr()]
                    while self.accept(","):
                        update.append(self.expr())
        self.take(")")
        self.loops += 1
        body = yield self.block()
        self.loops -= 1
        return Expr("loop", at, (word, init, cond, update, body))

    def insert(self, role, sigil):
        at = self.pos
        self.emit(at + len(sigil), role)
        if self.source[self.pos : self.pos + 1].isspace():
            raise VelaError(self.pos, "A name or opening parenthesis must immediately follow the insertion marker")
        if self.source.startswith("(", self.pos):
            result = self.parenthesized()
        else:
            result = Expr("id", self.pos, (self.identifier(),))
        if self.source[self.pos : self.pos + 1] not in " \t\r\n;{}" and not self.source.startswith(
            ("//", "/*"), self.pos
        ):
            raise VelaError(self.pos, "An inserted expression must occupy the entire value")
        return result

    def value(self, role="value"):
        if self.source.startswith("$", self.skip()):
            return self.insert(role, "$")
        token = self.xml_token(role)
        if token.kind == "word" and not ATOM.fullmatch(token.value):
            raise token.error("Enclose values containing special characters in double quotes")
        return Expr("str", token.offset, (token.value,))

    def element(self, at):
        tag = self.xml_token("tag", QNAME)
        check_name(tag)
        if tag.kind == "word" and tag.value in RESERVED:
            raise tag.error(f"Unsupported statement {tag.value}. Quote the name to use it as an XML element", "E_UNSUPPORTED")
        fields = self.fields()
        if self.accept(";", "end"):
            children = None
        elif raw := self.raw_text_block():
            value = Expr("str", raw.offset, (raw.value,))
            children = Block([Expr("literal", raw.offset, ("text", "", value))])
        else:
            children = yield self.block()
        return Expr("element", at, (tag, fields, children))

    def fields(self):
        fields = []
        named = False
        while self.peek() not in (";", "{"):
            if not self.peek() or self.peek() == "}":
                raise VelaError(self.pos, "Expected ; or { after the element header")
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
                    raise t.error("Positional arguments must be bare values or strings")
                value = Expr("str", t.offset, (t.value,))
            if named:
                raise VelaError(value.at, "Positional arguments must precede named attributes and spreads")
            fields.append(("arg", None, value))
        return fields

    def parenthesized(self):
        self.take("(")
        result = self.expr()
        self.take(")")
        return result

    def pattern(self, *, default=False, assign=False):
        word = self.peek()
        at = self.pos
        if word in ("[", "{"):
            self.take()
            obj = word == "{"
            close = "}" if obj else "]"
            items = []
            while self.peek() != close:
                if not obj and self.accept(","):
                    items.append(None)
                    continue
                start = self.pos
                if self.accept("..."):
                    target = self.pattern(assign=assign)
                    if obj and target.kind not in ("id", "get"):
                        raise VelaError(start, "An object rest pattern requires a single target")
                    rest = Expr("rest", start, (target,))
                    items.append((None, rest) if obj else rest)
                    if self.peek() != close:
                        raise VelaError(start, "A rest element must come last and cannot have a default value")
                    break
                if obj:
                    key, shorthand = self.field_name()
                    if self.accept(":"):
                        target = self.pattern(default=True, assign=assign)
                    elif shorthand and key not in RESERVED:
                        target = Expr("id", start, (key,))
                        if self.accept("="):
                            target = Expr("default", start, (target, self.expr()))
                    else:
                        raise VelaError(start, "Destructured fields require a binding target")
                    items.append((key, target))
                else:
                    items.append(self.pattern(default=True, assign=assign))
                if not self.accept(","):
                    break
            self.take(close)
            node = Expr("p_object" if obj else "p_array", at, (items,))
        elif assign:
            node = self.expr(PRECEDENCE["**"] + 1)
            self.target(node)
        else:
            node = Expr("id", at, (self.identifier(),))
        if default and self.accept("="):
            node = Expr("default", at, (node, self.expr()))
        return node

    def parameters(self):
        self.take("(")
        params = []
        names = set()
        while self.peek() != ")":
            at = self.pos
            if self.accept("..."):
                param = Expr("rest", at, (self.pattern(),))
                if self.peek() != ")":
                    raise VelaError(at, "A rest parameter must come last and cannot have a default value")
            else:
                param = self.pattern(default=True)
            for name in binding_names(param):
                if name in names:
                    raise VelaError(at, f"Duplicate parameter {name}", "E_NAME")
                names.add(name)
            params.append(param)
            if not self.accept(","):
                break
        self.take(")")
        return params

    def callable_body(self, params, kind="function"):
        saved = self.context, self.loops, self.switches
        self.context, self.loops, self.switches = kind, 0, 0
        body = yield self.block(params={name for p in params for name in binding_names(p)})
        self.context, self.loops, self.switches = saved
        return body

    def arrow(self, at, params):
        self.take("=>")
        body = run_blocks(self.callable_body(params)) if self.peek() == "{" else self.expr()
        return Expr("lambda", at, ("", params, body))

    def arguments(self):
        self.take("(")
        args = []
        while self.peek() != ")":
            start = self.pos
            if self.accept("..."):
                if self.peek() in (")", ",", ""):
                    raise VelaError(start, "Expected an expression after the argument spread operator")
                args.append(Expr("spread", start, (self.expr(),)))
            else:
                args.append(self.expr())
            if not self.accept(","):
                break
        self.take(")")
        return args

    def expr(self, minimum=1):
        left = self.prefix()
        chain = False
        while True:
            op = self.peek()
            p = self.pos
            if op in BANNED:
                raise VelaError(p, f"Unsupported operator {op}", "E_UNSUPPORTED")
            optional = op == "?."
            if optional:
                chain = True
                self.take()
                op = self.peek()
                if op not in ("(", "["):
                    op = "."
            elif chain and op not in (".", "[", "("):
                left = Expr("chain", left.at, (left,))
                chain = False
            if op == "(":
                left = Expr("optional_call" if optional else "call", p, (left, self.arguments()))
            elif op in (".", "["):
                if op == "[":
                    key = self.subscript()
                else:
                    if not optional:
                        self.take()
                    if not IDENT.fullmatch(self.peek()):
                        raise VelaError(self.pos, "Expected a field name")
                    key = Expr("str", self.pos, (self.take(),))
                left = Expr("optional_get" if optional else "get", p, (left, key))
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
                if op in ASSIGN and not (op == "=" and left.kind in ("p_array", "p_object")):
                    self.target(left)
                if op == "**" and left.kind == "unary":
                    raise VelaError(p, "Parenthesize a unary expression on the left of exponentiation")
                right = self.expr(PRECEDENCE[op] + int(op not in ASSIGN and op != "**"))
                if op in ("??", "||", "&&"):
                    for operand in (left, right):
                        if (
                            operand.kind == "binary"
                            and operand.args[0] in ("??", "||", "&&")
                            and (operand.args[0] == "??") != (op == "??")
                        ):
                            raise VelaError(p, "Use parentheses when combining ?? with && or ||")
                left = Expr("assign" if op in ASSIGN else "binary", p, (op, left, right))
            else:
                return left

    def target(self, node):
        if node.kind not in ("id", "get"):
            raise VelaError(node.at, "Invalid assignment target", "E_UNSUPPORTED")

    def subscript(self):
        self.take("[")
        expr = self.expr()
        self.take("]")
        return expr

    def audio_literal(self, at, match, sign=1):
        self.emit(match.end())
        value = sign * float(match[1])
        if not math.isfinite(value):
            raise VelaError(at, "Audio literals must be finite")
        if match[2].lower() == "db":
            value = power(10.0, value / 20)
            if not math.isfinite(value):
                raise VelaError(at, "Decibel gain exceeds the numeric range")
        return Expr("const", at, (value,))

    def prefix(self):
        word = self.peek()
        at = self.pos
        if word == "new":
            self.take()
            if self.peek() not in ("Map", "Set", "Path2D"):
                raise VelaError(at, f"Unsupported constructor {self.peek()}", "E_UNSUPPORTED")
            name = self.take()
            return Expr("new", at, (name, self.arguments() if self.peek() == "(" else []))
        if word in ("+", "-", "!", "~", "++", "--", "typeof"):
            self.take()
            # A prefix sign belongs to the decibel level. Binary subtraction
            # and negation of a parenthesized gain retain their usual meaning.
            if word in ("+", "-"):
                literal = AUDIO_LITERAL.match(self.source, self.skip())
                if literal and literal[2].lower() == "db":
                    return self.audio_literal(at, literal, -1 if word == "-" else 1)
            arg = self.expr(PRECEDENCE["**"] + 1)
            if len(word) == 2:
                self.target(arg)
                return Expr("update", at, (word, arg, True))
            return Expr("unary", at, (word, arg))
        if word == "(":
            if self.after_group() == "=>":
                return self.arrow(at, self.parameters())
            return Expr("group", at, (self.parenthesized(),))
        if word == "function":
            self.take()
            name = "" if self.peek() == "(" else self.identifier()
            params = self.parameters()
            body = run_blocks(self.callable_body(params))
            return Expr("lambda", at, (name, params, body))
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
                    raise VelaError(self.pos, "Missing } in template interpolation")
            return Expr("template", at, (parts,)) if len(parts) > 1 else Expr("str", at, (text,))
        if word in ("[", "{"):
            following = self.after_group()
            if following.startswith("=") and following not in ("=>", "=="):
                return self.pattern(assign=True)
            return self.collection(at, word)
        if NUMBER.fullmatch(word):
            if literal := AUDIO_LITERAL.match(self.source, at):
                return self.audio_literal(at, literal)
            return Expr("const", at, (number(self.take().replace("_", "")),))
        if word in ("null", "true", "false"):
            return Expr("const", at, ({"true": True, "false": False, "null": None}[self.take()],))
        name = self.identifier()
        if self.peek() == "=>":
            return self.arrow(at, [Expr("id", at, (name,))])
        return Expr("id", at, (name,))

    def field_name(self):
        key = self.peek()
        at = self.pos
        if key == "[":
            return self.subscript(), False
        shorthand = bool(IDENT.fullmatch(key))
        if key in ('"', "'"):
            key = normalize(self.prefix().args[0])
        elif shorthand:
            self.take()
        elif NUMBER.fullmatch(key):
            key = decimal(self.prefix().args[0])
        else:
            raise VelaError(at, "Objects require data fields", "E_UNSUPPORTED")
        if key == "__proto__":
            raise VelaError(at, "Prototype operations are unsupported", "E_UNSUPPORTED")
        return key, shorthand

    def collection(self, at, word):
        self.take()
        obj = word == "{"
        end = "}" if obj else "]"
        items = []
        while self.peek() != end:
            if self.accept("..."):
                items.append(("spread", None, self.expr()))
            elif obj:
                start = self.pos
                key, shorthand = self.field_name()
                if self.accept(":"):
                    value = self.expr()
                elif shorthand and key not in RESERVED:
                    value = Expr("id", start, (key,))
                else:
                    raise VelaError(self.pos, "Missing object field value")
                items.append(("field", key, value))
            else:
                if self.peek() == ",":
                    raise VelaError(self.pos, "Sparse arrays are unsupported", "E_UNSUPPORTED")
                items.append(("item", None, self.expr()))
            if not self.accept(","):
                break
        self.take(end)
        return Expr("object" if obj else "array", at, (items,))
