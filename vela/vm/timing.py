"""Fuse direct progress scaling with normalization of authored time marks."""

import math
from dataclasses import replace
from fractions import Fraction

from ..common.errors import VelaError
from ..syntax.parser import Block, Expr, binding_names, run_blocks
from ..syntax.walk import is_declaration, walk
from .runtime import Cell, Closure, Env


def _ungroup(expr):
    while expr.kind == "group":
        expr = expr.args[0]
    return expr


def _products(fn):
    """Find simple products of the unmodified first callback parameter."""
    if not fn.params or any(param.kind != "id" for param in fn.params):
        return ()
    progress = fn.params[0].args[0]
    local = {param.args[0] for param in fn.params}
    candidates = []

    def writes(node):
        return node.kind in ("assign", "update") and progress in binding_names(node.args[1])

    for node in walk(fn.body, enter_functions=False):
        if writes(node):
            return ()
        if is_declaration(node):
            names = set(binding_names(node))
            if progress in names:
                return ()
            local.update(names)
        if node.kind in ("lambda", "function"):
            # A nested closure can write a captured parameter. Its own
            # multiplications are not part of this callback's sampling plan.
            if node.args[0] == progress or any(writes(child) for child in walk(node)):
                return ()
            if node.kind == "function":
                local.add(node.args[0])
        if node.kind != "binary" or node.args[0] != "*":
            continue
        a, b = map(_ungroup, node.args[1:])
        if b.kind == "id" and b.args[0] == progress:
            a, b = b, a
        if a.kind == "id" and a.args[0] == progress:
            candidates.append((node, b))
    return [(node, k) for node, k in candidates
            if k.kind in ("const", "unary") or (k.kind == "id" and k.args[0] not in local)]


def _factor(fn, k):
    if k.kind == "const":
        return k.args[0]
    if k.kind == "unary":
        op, arg = k.args
        literal = _ungroup(arg)
        if op in ("+", "-") and literal.kind == "const" and type(literal.args[0]) is float:
            return literal.args[0] if op == "+" else -literal.args[0]
        return None
    # Observe captured constants for incremental builds. An unexecuted branch
    # must not turn a missing or still uninitialized name into a compile error.
    try:
        cell = fn.env.resolve(k.args[0], k.at, allow_missing=True)
    except VelaError:
        return None
    return cell.value if cell is not None and not cell.writable else None


def _lower(item, slots):
    """Replace products in this scope only. Blocks may be arbitrarily deep."""
    if isinstance(item, Expr):
        if item.kind in ("lambda", "function"):
            return item
        if id(item) in slots:
            return Expr("id", item.at, (slots[id(item)],))
        return replace(item, args=(yield _lower(item.args, slots)))
    if isinstance(item, Block):
        body = Block()
        for stmt in item.code:
            body.append((yield _lower(stmt, slots)))
        return body
    if isinstance(item, (list, tuple)):
        result = []
        for child in item:
            result.append((yield _lower(child, slots)))
        return type(item)(result)
    return item


def bind_motion(vm, fn, at, count, clock, *, batch=True):
    """Share the same lowered body across both interpreters and numeric plans."""
    def bind(f):
        return vm.bind_callback(f, at, count) if batch else lambda args: vm.call(f, args, at)

    if clock is None or clock.ratios is None or not isinstance(fn, Closure):
        return bind(fn)

    key = id(fn.body), id(fn.params)
    if key not in vm.motion_plans:
        vm.motion_plans[key] = _products(fn), {}
    candidates, bodies = vm.motion_plans[key]
    scales = {}
    for node, operand in candidates:
        k = _factor(fn, operand)
        if type(k) is float and k and math.isfinite(k):
            scales[id(node)] = k
    if not scales:
        return bind(fn)

    # Only cache syntax. Different invocations of the same macro may capture
    # different constants. Integer slots cannot collide with VELA identifiers.
    vm.charge(at, 0, 128 + len(scales) * 256)
    shape = tuple(scales)
    if shape not in bodies:
        slots = {node: i for i, node in enumerate(scales)}
        bodies[shape] = run_blocks(_lower(fn.body, slots))
    env = Env(fn.env)
    factors = {}
    for slot, k in enumerate(scales.values()):
        if k not in factors:
            # Writable cells are live inputs even when the numeric VM folds
            # other constants in this callback.
            factors[k] = Fraction(str(k)), Cell(0.0, True)
        env[slot] = factors[k][1]
    call = bind(replace(fn, body=bodies[shape], env=env))
    ratios = clock.ratios

    def sample(args):
        ratio = ratios[int(args[1])]
        vm.charge(at, 2 * len(factors))
        for factor, cell in factors.values():
            cell.value = float(ratio * factor) if ratio else math.copysign(0.0, factor)
        return call(args)

    return sample
