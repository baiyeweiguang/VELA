"""Conservative proofs for eliding waveform calls in a visual-only build."""

from collections import Counter
from functools import cached_property

from .model import VelaError
from .parser import Block, Expr, binding_names
from .runtime import Closure
from .stdaudio import Wave
from .stdlib import Native
from .values import MATH


def _declaration(node):
    # The parser also uses "const" for a literal number, boolean or null.
    return node.kind in ("let", "const") and isinstance(node.args[0], tuple)


def _walk(root):
    """Visit syntax once, including parameter defaults, without recursing on blocks."""
    pending = [root]
    while pending:
        node = pending.pop()
        if isinstance(node, Block):
            pending.extend(node.code)
        elif isinstance(node, Expr):
            yield node
            if _declaration(node):
                for pattern, init in node.args:
                    # Declaring a scalar binding does not read it.
                    if pattern.kind != "id":
                        pending.append(pattern)
                    pending.append(init)
            else:
                pending.extend(node.args)
        elif isinstance(node, (list, tuple)):
            pending.extend(node)


def _uses(nodes):
    return Counter(node.args[0] for node in nodes if node.kind in ("id", "new"))


def _once(program):
    """Statements outside any macro, loop, or other re-entrant context."""
    pending = [(program, True)]
    while pending:
        block, tail = pending.pop()
        for node in reversed(block.code):
            if node.kind == "setting" and node.args[0].value == "!sound":
                yield node.at, tail
            elif node.kind in ("element", "block", "setting") and isinstance(node.args[-1], Block):
                pending.append((node.args[-1], tail))
            elif node.kind == "if":
                pending.extend((branch, tail) for branch in node.args[1:] if branch)
            # A literal leaf after a sound cannot observe any state it writes.
            if (
                node.kind != "element"
                or node.args[2] is not None
                or any(value.kind != "str" for _, _, value in node.args[1])
            ):
                tail = False


def _capture(fn, name, locals_):
    if name not in locals_:
        try:
            cell = fn.env.resolve(name, 0, allow_missing=True)
        except VelaError:  # Not yet initialized.
            return None
        if cell and not cell.writable:
            return cell.value


def _pure_native(fn):
    return isinstance(fn, Native) and (
        fn.name in MATH or fn.name in ("noise", "std:audio.hz", "std:audio.amp", "std:audio.db")
        or fn.name.startswith("mdct[")
    )


class AudioDependencies:
    def __init__(self, program):
        self.program = program
        self.uses = None
        self.owners = {}
        # Repeated events often share code but capture different values.
        self.summaries = {}

    @cached_property
    def once(self):
        return dict(_once(self.program))

    def _private(self, stmt, fn, writes, refs):
        # An outer scalar cannot escape if all its uses are inside a callback
        # that can only run at this one declaration. Count by spelling: shadowing
        # may prevent an optimization but can never hide an external reader.
        if stmt.at not in self.once:
            return False
        if self.uses is None:
            self.uses = Counter()
            for node in _walk(self.program):
                if node.kind in ("id", "new"):
                    self.uses[node.args[0]] += 1
                elif node.kind == "function":
                    self.owners[id(node.args[2])] = node.args[0]
                elif node.kind == "const" and _declaration(node):
                    for pattern, init in node.args:
                        if pattern.kind == "id" and init and init.kind == "lambda":
                            self.owners[id(init.args[2])] = pattern.args[0]
        wave = [value for kind, _, value in stmt.args[1] if kind == "arg"][-1]
        if wave.kind == "id":
            name = wave.args[0]
            if self.owners.get(id(fn.body)) != name or self.uses[name] != 1:
                return False
        elif wave.kind != "lambda" or wave.args[2] is not fn.body:
            return False
        return all(self.uses[name] == refs[name] for name in writes)

    @staticmethod
    def _inspect(fn):
        # Defaults run before the function body's local scope exists.
        if any(p.kind != "id" for p in fn.params):
            return None
        local = {p.args[0] for p in fn.params}
        if isinstance(fn.body, Block):
            local.update(fn.body.bindings)
        shadowed = local.copy()
        writes, calls = set(), set()
        nodes = list(_walk((fn.params, fn.body)))
        for node in nodes:
            kind, args = node.kind, node.args
            # Iterators can be consumed by destructuring or spreading. Nested
            # functions, indirect calls and object writes can escape via aliases.
            if kind in ("seed", "p_array", "spread", "new", "function", "lambda"):
                return None
            if kind == "loop" and args[0] == "of":
                return None
            if kind == "array" and any(item[0] == "spread" for item in args[0]):
                return None
            if _declaration(node):
                shadowed.update(binding_names(node))
            if kind in ("assign", "update"):
                if args[1].kind != "id":
                    return None
                writes.add(args[1].args[0])
            if kind in ("call", "optional_call"):
                callee = args[0]
                if callee.kind == "id":
                    calls.add((callee.args[0], False))
                elif callee.kind == "get":
                    obj, prop = callee.args
                    if obj.kind != "id" or prop.kind != "str" or prop.args[0] not in MATH:
                        return None
                    calls.add((obj.args[0], True))
                else:
                    return None
        return shadowed, calls, writes - local, _uses(nodes)

    def can_skip(self, stmt, fn):
        if self.once.get(stmt.at):
            # No remaining expressions can observe callback effects.
            return True
        pending, seen = [fn], set()
        while pending:
            target = pending.pop()
            if _pure_native(target) or target in seen:
                continue
            if isinstance(target, Wave):
                seen.add(target)
                pending.extend(x for x in target.args if not isinstance(x, float))
                continue
            if not isinstance(target, Closure) or len(seen) >= 64:
                return False
            seen.add(target)
            key = id(target.body)
            if key not in self.summaries:
                self.summaries[key] = self._inspect(target)
            summary = self.summaries[key]
            if summary is None:
                return False
            shadowed, calls, writes, refs = summary
            if writes and (target is not fn or not self._private(stmt, fn, writes, refs)):
                return False
            for name, math_method in calls:
                callee = _capture(target, name, shadowed)
                if math_method:
                    if callee != Native("Math"):
                        return False
                elif isinstance(callee, (Closure, Native)):
                    pending.append(callee)
                else:
                    return False
        return True
