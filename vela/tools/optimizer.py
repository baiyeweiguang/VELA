"""Greedy, whole-file, exact extraction on a static XML representation."""

from __future__ import annotations

import re
from collections import Counter
from copy import deepcopy
from itertools import combinations

from ..common.errors import VelaError
from ..compiler import Compiler, compile_svg
from ..svg.model import Element
from ..syntax.formatting import format_source
from ..syntax.parser import RESERVED, Parser
from .importer import Plan, attributes, key, quote, read_xml, signature


def static(block):
    for stmt in block.code:
        if stmt.kind == "literal":
            if stmt.args[2].kind != "str":
                return False
        elif stmt.kind == "element":
            _, fields, children = stmt.args
            if any(kind == "spread" or v.kind != "str" for kind, _, v in fields):
                return False
            if children and not static(children):
                return False
        else:
            return False
    return True


def variable(plan):
    n = len(plan.definitions)
    return chr(ord("a") + n) if n < 26 else f"v{n}"


def js_value(value):
    # Numbers are safe only where their printed spelling cannot change.
    return value if re.fullmatch(r"0|[1-9][0-9]{0,13}", value) else quote(value)


def js_key(name):
    return (
        name if re.fullmatch("[a-zA-Z_$][a-zA-Z_$0-9]*", name) and name not in RESERVED else quote(name)
    )


def collect(doc):
    values, groups, trees = Counter(), Counter(), Counter()
    nodes = {}
    stack = [(n, True) for n in doc.nodes]
    while stack:
        node, root = stack.pop()
        if not isinstance(node, Element):
            values[node.value] += 1
            continue
        if not root:
            k = key(node)
            trees[k] += 1
            nodes[k] = node
        args, attrs = attributes(node, root)
        values.update(args)
        values.update(attrs.values())
        group = frozenset(
            (k, v) for k, v in attrs.items() if k != "__proto__" and not k.startswith("xmlns")
        )
        if len(group) >= 2:
            groups[group] += 1
        stack.extend((n, False) for n in node.children)
    return values, groups, trees, nodes


def common_groups(groups):
    # Frequent intersections are useful even if every element also has a unique id.
    unique = list(groups)[:256]
    candidates = {g for g, n in groups.items() if n > 1}
    for a, b in combinations(unique, 2):
        if len(a & b) >= 2:
            candidates.add(a & b)
    rank = lambda g: (
        sum(n for h, n in groups.items() if g <= h) * sum(len(k) + len(v) for k, v in g),
        sorted(g),
    )
    return sorted(candidates, key=rank, reverse=True)[:96]


class Search:
    def __init__(self, doc, baseline, count, version):
        self.doc = doc
        self.version = version
        self.expected = signature(doc)
        self.text = baseline
        self.plan = Plan()
        self.count = count
        self.cost = count(baseline)
        self.report = []

    def try_plan(self, stage, candidate):
        text = candidate.source(self.doc, self.version)
        cost = self.count(text)
        if cost >= self.cost:
            return
        try:
            if self.expected != signature(read_xml(compile_svg(text))):
                return
        except VelaError:
            return
        self.report.append(
            {"pass": stage, "before": self.cost, "after": cost, "saved": self.cost - cost}
        )
        self.text, self.cost, self.plan = text, cost, candidate

    def sequences(self, values):
        for value in values:
            if not 2 <= value.count(";") <= 4096 or value in self.plan.values:
                continue
            frames = value.split(";")
            repeated = {s for s, n in Counter(frames).items() if n > 1 and len(s) >= 3}
            if not repeated:
                continue
            p = deepcopy(self.plan)
            parts = []
            for frame in frames:
                if frame in repeated and frame not in p.values:
                    name = variable(p)
                    p.definitions.append(f"const {name}={quote(frame)};")
                    p.values[frame] = "$" + name
                ref = p.values.get(frame)
                parts.append(ref[1:] if ref else js_value(frame))
            code = "[" + ",".join(parts) + '].join(";")'
            p.values[value] = "$(" + code + ")"
            if values[value] > 1:
                name = variable(p)
                p.definitions.append(f"const {name}={code};")
                p.values[value] = "$" + name
            self.try_plan("sequence", p)

    def run(self):
        values, groups, trees, nodes = collect(self.doc)
        self.sequences(values)
        for value, n in values.most_common():
            if n < 2 or len(value) < 4 or value in self.plan.values:
                continue
            p = deepcopy(self.plan)
            name = variable(p)
            p.definitions.append(f"const {name}={quote(value)};")
            p.values[value] = "$" + name
            self.try_plan("string", p)
        for k, n in reversed(list(trees.items())):
            if n < 2:
                continue
            p = deepcopy(self.plan)
            name = variable(p)
            p.definitions.append(f"macro {name}(){{" + p.render(nodes[k]) + "}")
            p.macros[k] = name
            self.try_plan("macro", p)
        for group in common_groups(groups):
            p = deepcopy(self.plan)
            name = variable(p)
            fields = []
            for k, v in sorted(group):
                code = p.values[v][1:] if v in p.values else js_value(v)
                fields.append(js_key(k) + ":" + code)
            p.definitions.append(f"const {name}={{" + ",".join(fields) + "};")
            p.groups.append((group, name))
            self.try_plan("attributes", p)
        return self.text, self.report


def _same_audio(a, b):
    # The full mix can be identical even if the individual tracks changed.
    if a.audio != b.audio or len(a.audio_events) != len(b.audio_events):
        return False
    return all(
        (x.track, x.start, x.channels, x.pcm) == (y.track, y.start, y.channels, y.pcm)
        for x, y in zip(a.audio_events, b.audio_events)
    )


def optimize(source, encoding="o200k_base", *, report=None, seed=None, filename=None, modules=None):
    from .token_count import tokenizer

    count, _ = tokenizer(encoding)
    vm = Compiler(source, seed=seed, filename=filename, modules=modules)
    output = vm.compile()
    compact = format_source(source, compact=True)
    check = Compiler(compact, seed=vm.seed, filename=filename, modules=modules)
    if check.compile() != output or not _same_audio(check, vm):
        raise VelaError(0, "Formatting changed the output", "E_XML")
    baseline = min([source, compact], key=count)
    if vm.module_graph or vm.opaque or not static(Parser(source).parse()):
        return baseline
    doc = read_xml(output)
    search = Search(doc, baseline, count, vm.version)
    search.try_plan("canonical", Plan())
    text, changes = search.run()
    if report is not None:
        report.extend(changes)
    return text
