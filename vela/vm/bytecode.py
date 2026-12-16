"""Lower one expression to forward-only stack code for the native VM.

Each instruction has an opcode, source offset, operand and branch target.
The syntax tree and code stay private to a single compiler invocation.
"""

from ..common.errors import VelaError
from ..syntax.parser import Expr, run_blocks


class _Builder:
    def __init__(self):
        self.code = []

    def emit(self, op, at, arg=None):
        position = len(self.code)
        self.code.append((op, at, arg, 0))
        return position

    def patch(self, position):
        op, at, arg, _ = self.code[position]
        self.code[position] = (op, at, arg, len(self.code))

    def address(self, node):
        if node.kind == "id":
            self.emit("REF", node.at, node.args[0])
            return
        obj, prop = node.args
        yield self.value(obj)
        if node.kind == "optional_get":
            self.emit("OPTIONAL", node.at)
        yield self.value(prop)
        self.emit("KEY", node.at)

    def callee(self, node, visual):
        # Parentheses terminate a chain but preserve a method's receiver.
        while node.kind == "group":
            node = node.args[0]
        if node.kind == "chain":
            mark = self.emit("MARK", node.at, True)
            yield self.callee(node.args[0], visual)
            self.emit("END_CHAIN", node.at)
            self.patch(mark)
        elif node.kind in ("id", "get", "optional_get"):
            yield self.address(node)
            self.emit("CALLEE", node.at, visual)
        else:
            self.emit("PUSH", node.at, None)
            yield self.value(node)

    def arguments(self, params, at):
        spread = any(arg.kind == "spread" for arg in params)
        self.emit("ARGS", at)
        for arg in params:
            if arg.kind == "spread":
                yield self.value(arg.args[0])
                self.emit("EXTEND", arg.at)
            else:
                # With a spread anywhere in the call, ordinary arguments
                # reserve their slot before evaluating possible side effects.
                if spread:
                    self.emit("RESERVE_ARG", arg.at)
                yield self.value(arg)
                self.emit("ARG", arg.at)

    def collection(self, node):
        obj = node.kind == "object"
        self.emit("OBJECT" if obj else "ARRAY", node.at)
        for kind, key, item in node.args[0]:
            if isinstance(key, Expr):
                yield self.value(key)
                self.emit("KEY", key.at)
            elif kind == "field":
                self.emit("PUSH", node.at, key)
            yield self.value(item)
            if kind == "spread":
                self.emit("MERGE" if obj else "EXTEND", node.at)
            else:
                self.emit("FIELD" if obj else "APPEND", node.at)

    def assignment(self, node):
        op, target, rhs = node.args
        if target.kind in ("p_array", "p_object"):
            yield self.value(rhs)
            self.emit("BIND", node.at, target)
            return
        yield self.address(target)
        if node.kind == "update":
            self.emit("UPDATE", node.at, (op, rhs))
            return
        if op != "=":
            self.emit("READ_KEEP", node.at)
        logical = op in ("&&=", "||=", "??=")
        if logical:
            skip = self.emit("TEST_SET", node.at, op[:-1])
        yield self.value(rhs)
        if op != "=" and not logical:
            self.emit("BINARY", node.at, op[:-1])
        self.emit("STORE", node.at)
        if logical:
            self.patch(skip)

    def value(self, node, visual=False):
        kind, at, args = node.kind, node.at, node.args
        # The reference interpreter charges on entry, before evaluating children.
        self.emit("TICK", at)
        if kind in ("const", "str"):
            self.emit("PUSH" if kind == "const" else "STRING", at, args[0])
        elif kind == "group":
            yield self.value(args[0])
        elif kind == "id":
            self.emit("LOAD", at, args[0])
        elif kind in ("get", "optional_get"):
            yield self.address(node)
            self.emit("READ", at)
        elif kind == "chain":
            mark = self.emit("MARK", at, False)
            yield self.value(args[0], visual)
            self.emit("END_CHAIN", at)
            self.patch(mark)
        elif kind == "template":
            self.emit("ARGS", at)
            for part in args[0]:
                if isinstance(part, str):
                    self.emit("PUSH", at, part)
                else:
                    yield self.value(part)
                    self.emit("TEXT", at)
                self.emit("ARG", at)
            self.emit("JOIN", at)
        elif kind in ("object", "array"):
            yield self.collection(node)
        elif kind == "choose":
            yield self.value(args[0])
            branch = self.emit("BRANCH", at)
            yield self.value(args[1])
            end = self.emit("JUMP", at)
            self.patch(branch)
            yield self.value(args[2])
            self.patch(end)
        elif kind == "unary":
            op, operand = args
            if op == "typeof":
                while operand.kind == "group":
                    operand = operand.args[0]
                if operand.kind == "id":
                    self.emit("TYPEOF_ID", operand.at, operand.args[0])
                    return
            yield self.value(operand)
            self.emit("UNARY", at, op)
        elif kind == "binary":
            op, left, right = args
            yield self.value(left)
            if op in ("&&", "||", "??"):
                skip = self.emit("TEST", at, op)
                yield self.value(right)
                self.patch(skip)
            else:
                yield self.value(right)
                self.emit("BINARY", at, op)
        elif kind in ("assign", "update"):
            yield self.assignment(node)
        elif kind == "lambda":
            self.emit("CLOSURE", at, args)
        elif kind == "new":
            self.emit("CHECK_NEW", at, args[0])
            yield self.arguments(args[1], at)
            self.emit("CONSTRUCT", at, args[0])
        elif kind in ("call", "optional_call"):
            yield self.callee(args[0], visual)
            if kind == "optional_call":
                self.emit("OPTIONAL", at)
            yield self.arguments(args[1], at)
            self.emit("CALL", at, visual)
        else:
            raise VelaError(at, f"Cannot evaluate expression {kind}", "E_UNSUPPORTED")


def lower(node):
    builder = _Builder()
    run_blocks(builder.value(node, visual=True))
    return builder.code
