"""Project builds reuse evaluated values. Ordinary compilations require no disk access."""

from __future__ import annotations

import json
from contextlib import contextmanager
from dataclasses import astuple
from weakref import WeakKeyDictionary

from ..compiler import Compiler
from ..syntax.parser import binding_names, run_blocks
from ..vm.runtime import Closure
from . import tree
from .inputs import DECLINE, Syntax, binding, detached
from .query import Meter, Query
from .store import Store, digest, encode, fingerprint


class IncrementalCompiler(Compiler):
    """One compilation against the last successfully published entry graph."""

    active_query = None

    def __init__(self, source, directory=None, *, store=None, **options):
        super().__init__(source, **options)
        self.syntax = Syntax()
        self.store = store if store is not None else Store(directory)
        self.prefix = None
        self.calls_per_body = {}
        self.buffer_digests = WeakKeyDictionary()

    def buffer_digest(self, owner, data):
        # A large immutable array or sample can feed many short events. Hash
        # once per owner, without keeping the payload alive for the whole build.
        key = self.buffer_digests.get(owner)
        if key is None:
            key = self.buffer_digests[owner] = digest(data)
        return key

    def query_key(self, kind, context):
        if self.prefix is None:
            self.prefix = fingerprint([self.vm, self.optimization, self.numeric_enabled,
                                       self.strict_svg, astuple(self.limits)])
        return fingerprint((self.prefix, kind, context))

    def manifest(self, output):
        return {**super().manifest(output), "incremental": dict(self.store.stats)}

    def reset_random(self, seed):
        if self.active_query:
            self.active_query.meter.reset = True
        super().reset_random(seed)

    def call(self, fn, args, at, receiver=None, sink=None):
        if (self.active_query or self.stack or not isinstance(fn, Closure) or fn.macro
                or self.active_scene or self.sample or self.cancel or self.on_step):
            return super().call(fn, args, at, receiver, sink)
        # Avoid one persistent entry per point of a long map or recurrence.
        key = id(fn.body)
        count = self.calls_per_body.get(key, 0)
        if count >= 64:
            return super().call(fn, args, at, receiver, sink)
        self.calls_per_body[key] = count + 1
        try:
            code, positions, _ = self.syntax.describe(fn.body, fn.params)
            # Library initializers have stricter rules for random and scene queries.
            q = Query(self, "function", code, fn.env, args, positions,
                      context=self.initializing_module)
            data = q.lookup()
            if data is not None:
                return json.loads(data)
        except DECLINE:
            return super().call(fn, args, at, receiver, sink)
        with q.evaluate():
            result = super().call(fn, args, at, receiver, sink)
        q.publish(lambda: encode(detached(result, q.reads)))
        return result

    def execute_library(self, unit, sink):
        # Only declarations live at this level. Dispatch them through statement()
        # on both backends, leaving expressions and function bodies to the VM.
        if self.cancel or self.on_step:
            return super().execute_library(unit, sink)
        run_blocks(super().execute_block(unit.block, unit, sink))

    def library_constant(self, stmt, env, execute):
        # Rebuild closures in the current scope. Only replay independent data,
        # never cells, shared objects or a reference into a previous build.
        try:
            code, positions, names = self.syntax.describe(stmt)
            q = Query(self, "module_const", code, env, [], positions)
            data = q.lookup()
        except DECLINE:
            yield from execute
            return
        targets = tuple(binding_names(stmt))
        if data is not None:
            for name, value in zip(targets, json.loads(data), strict=True):
                env[name].value = value
            return
        with q.evaluate(names, outputs=set(targets)):
            yield from execute
        q.publish(lambda: encode(detached([env[name].value for name in targets], q.reads)))

    def fragment_boundary(self, sink):
        # Cached SVG fragments skip macro and iteration commits. Keep executing
        # these boundaries when observed. Other value and projection caches remain usable.
        if self.active_scene or self.cancel or self.on_step or self.observer is not None:
            return False
        if self.module_graph and self.stack:
            # An imported scene can own the whole canvas, or combine audio and
            # projections. Its enclosing batch cannot be replayed as an SVG
            # fragment, but independent children can still be reused.
            return not self.active_query or not self.active_query.reads.valid
        return not self.active_query and not self.stack and sink.visible

    def statement(self, stmt, env, sink):
        execute = super().statement(stmt, env, sink)
        if (self.initializing_module and stmt.kind == "const" and sink is not None
                and not self.active_query and not self.cancel and not self.on_step
                and any(expr.kind not in ("const", "str", "id", "lambda") for _, expr in stmt.args)):
            yield from self.library_constant(stmt, env, execute)
            return
        if (sink is None or stmt.kind not in ("element", "loop") or not self.fragment_boundary(sink)
                or (stmt.kind == "element" and (sink.root or (
                    stmt.args[2] is None and sink.timeline is None)))):
            yield from execute
            return
        if stmt.kind == "loop":
            # A loop of direct macro calls benefits from per-instance reuse
            # when just one item of its input changes.
            body = stmt.args[-1].code
            if len(body) == 1 and body[0].kind == "expr" and body[0].args[0].kind == "call":
                callee = body[0].args[0].args[0]
                if callee.kind == "id":
                    cell = binding(env, callee.args[0])
                    if cell and isinstance(cell.value, Closure) and cell.value.macro:
                        yield from execute
                        return
        with self.fragment(stmt, env, sink, loop=stmt.kind == "loop") as needed:
            if needed:
                yield from execute

    def emit(self, stmt, env, sink):
        execute = super().emit(stmt, env, sink)
        if self.active_query and stmt.kind == "setting" and stmt.args[0].value == "!sound":
            # Declarations append events even in a visual-only run.
            self.active_query.reads.valid = False
        # Native VM statement dispatch also goes through the shared SVG emitter.
        if (self.vm["used"] == "cpp" and not sink.root and stmt.kind == "element"
                and (stmt.args[2] is not None or sink.timeline) and self.fragment_boundary(sink)):
            with self.fragment(stmt, env, sink) as needed:
                if needed:
                    yield from execute
        else:
            yield from execute

    def expand(self, fn, env, sink, at):
        if self.active_scene or sink.root or self.cancel or self.on_step or self.observer is not None:
            return super().expand(fn, env, sink, at)
        if self.active_query:
            if not self.module_graph:
                return super().expand(fn, env, sink, at)
            if self.active_query.reads.valid:
                body = fn.body.code
                if not body or self.sources.lookup(at) is self.sources.lookup(body[0].at):
                    return super().expand(fn, env, sink, at)
                # Split at an imported macro call. Replaying the outer query
                # would otherwise skip the child and its dependency checks.
                self.active_query.reads.valid = False
        # Parameter evaluation and its effects have already happened.
        with self.fragment(fn.body, env, sink, macro=fn) as needed:
            if needed:
                super().expand(fn, env, sink, at)

    @contextmanager
    def fragment(self, node, env, sink, *, loop=False, macro=None):
        try:
            code, positions, names = self.syntax.describe(node)
            positions = positions.copy()
            context = tree.context(sink, positions)
            args = []
            if macro:
                context.extend([macro.scope, list(env)])
                args = [cell.value for cell in env.values()]
            if self.stack:
                context.append([name for name, _ in self.stack])
                positions.extend(at for _, at in self.stack)
            kind = "loop" if loop else "macro" if macro else "visual"
            q = Query(self, kind, code, env, args, positions, context)
            data = q.lookup()
        except DECLINE:
            yield True
            return
        if data is not None:
            fragment, writes = json.loads(data)
            for index, value in writes:
                target = q.reads.snapshot.keep[index]
                if isinstance(target, list):
                    target.extend(value)
                else:
                    target.value = value
            nodes = tree.unpack(self, fragment, q.reads.anchors, prefix=sink.trace)
            sink.nodes.extend(nodes)
            if sink.visible:
                for child in nodes:
                    self.register(child)
            yield False
            return

        first = len(sink.nodes)
        with q.evaluate(names):
            yield True
        if self.store.read_only or not q.reads.valid or (sink.root and len(sink.nodes) > first):
            return
        writes = q.reads.loop_writes() if loop else []
        if len(sink.nodes) > first or writes:
            def pack():
                detached([value for _, value in writes], q.reads)
                return encode([tree.pack(self, sink.nodes[first:], q.reads.anchors, (), prefix=sink.trace), writes])

            q.publish(pack, loop=loop)

    def render_scene(self, scene):
        from . import projection

        # By this point camera changes, callbacks and state writes have run.
        if self.active_query:
            self.active_query.reads.valid = False
        if self.cancel or self.on_step or self.backend3d.timings:
            return super().render_scene(scene)
        try:
            inputs, anchors, artwork = tree.scene_inputs(self, scene)
        except DECLINE:
            return super().render_scene(scene)
        backend = self.backend3d
        backend.ensure(scene.at)
        key = self.query_key("projection", [backend.used, backend.build_info, inputs,
                                            self.projection_digits, self.visual_error])
        meter = Meter(self)
        for row in self.store.candidates(key):
            if row["inputs"] == inputs and meter.fits(row["meta"]):
                data = self.store.get(key, row)
                if data is not None:
                    meter.apply(row["meta"])
                    return projection.unpack(self, json.loads(data), anchors, scene.shapes)
        first = len(self.projected)
        nodes = list(super().render_scene(scene))
        if self.store.read_only:
            return nodes
        try:
            data = encode(projection.pack(self, nodes, anchors, self.projected[first:], scene.shapes, artwork))
            self.store.put(key, "projection", inputs, data, meter.delta())
        except DECLINE:
            pass
        return nodes
