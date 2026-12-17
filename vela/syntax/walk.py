"""Shared syntax traversal for audio analysis and incremental input snapshots."""

from .parser import Block, Expr


def is_declaration(node):
    # The parser also uses "const" for a literal number, boolean or null.
    return node.kind in ("let", "const") and isinstance(node.args[0], tuple)


def walk(root, *, enter_functions=True):
    """Visit syntax once, including parameter defaults, without recursing on blocks."""
    pending = [root]
    while pending:
        node = pending.pop()
        if isinstance(node, Block):
            pending.extend(node.code)
        elif isinstance(node, Expr):
            yield node
            if not enter_functions and node.kind in ("function", "lambda", "macro"):
                continue
            if is_declaration(node):
                for pattern, init in node.args:
                    # Declaring a scalar binding does not read it.
                    if pattern.kind != "id":
                        pending.append(pattern)
                    pending.append(init)
            else:
                pending.extend(node.args)
        elif isinstance(node, (list, tuple)):
            pending.extend(node)
