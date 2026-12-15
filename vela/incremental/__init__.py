"""Project builds reuse evaluated values. Ordinary compilations require no disk access."""

from __future__ import annotations

import json
from contextlib import contextmanager
from dataclasses import astuple

from ..compiler import Compiler
from ..native3d import load_backend
from ..runtime import Closure
from . import tree
from .inputs import DECLINE, Syntax, binding, detached
from .query import Meter, Query
from .store import Store, encode, fingerprint


class IncrementalCompiler(Compiler):
    """One compilation against the last successfully published entry graph."""

    active_query = None

    def __init__(self, source, directory, **options):
        super().__init__(source, **options)
        self.syntax = Syntax()
        self.store = Store(directory)
        self.prefix = None
        self.calls_per_body = {}

    def query_key(self, kind, context):
        if self.prefix is None:
            self.prefix = fingerprint([self.version, self.vm, self.optimization,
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
            q = Query(self, "function", code, fn.env, args, positions)
            data = q.lookup()
            if data is not None:
                return json.loads(data)
        except DECLINE:
            return super().call(fn, args, at, receiver, sink)
        with q.evaluate():
            result = super().call(fn, args, at, receiver, sink)
        q.publish(lambda: encode(detached(result, q.reads)))
        return result

    def statement(self, stmt, env, sink):
        execute = super().statement(stmt, env, sink)
        if (self.active_query or self.active_scene or self.stack or self.cancel or self.on_step
                or sink is None or not sink.visible or stmt.kind not in ("element", "loop")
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
        if (self.vm["used"] == "cpp" and not self.active_query and not self.active_scene
                and not self.cancel and not self.on_step and not sink.root and sink.visible
                and stmt.kind == "element" and (stmt.args[2] is not None or sink.timeline)):
            with self.fragment(stmt, env, sink) as needed:
                if needed:
                    yield from execute
        else:
            yield from execute

    def expand(self, fn, env, sink, at):
        if self.active_query or self.active_scene or sink.root or self.cancel or self.on_step:
            return super().expand(fn, env, sink, at)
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
                context.extend([macro.scope, list(env), [name for name, _ in self.stack]])
                positions.extend(at for _, at in self.stack)
                args = [cell.value for cell in env.values()]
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
            nodes = tree.unpack(self, fragment, q.reads.anchors)
            sink.nodes.extend(nodes)
            if sink.visible:
                for child in nodes:
                    self.register(child)
            yield False
            return

        first = len(sink.nodes)
        with q.evaluate():
            if self.vm["used"] == "cpp":
                # Native lookups can bypass Env.resolve. Track all possible
                # free names at this boundary, including transitive captures.
                for name in names:
                    q.reads.observe(name)
            yield True
        if not q.reads.valid or (sink.root and len(sink.nodes) > first):
            return
        writes = q.reads.loop_writes() if loop else []
        if len(sink.nodes) > first or writes:
            def pack():
                detached([value for _, value in writes], q.reads)
                return encode([tree.pack(self, sink.nodes[first:], q.reads.anchors, ()), writes])

            q.publish(pack, loop=loop)

    def render_scene(self, scene):
        # By this point camera changes, callbacks and state writes have run.
        if self.active_query:
            self.active_query.reads.valid = False
        if self.cancel or self.on_step or self.backend3d.timings:
            return super().render_scene(scene)
        try:
            inputs, anchors = tree.scene_inputs(self, scene)
        except DECLINE:
            return super().render_scene(scene)
        backend = self.backend3d
        if backend.used is None:
            backend.module, backend.build_info = load_backend(backend.requested, scene.at)
            backend.used = "cpp" if backend.module else "python"
        key = self.query_key("projection", [backend.used, backend.build_info, inputs,
                                            self.projection_digits, self.visual_error])
        meter = Meter(self)
        for row in self.store.candidates(key):
            if row["inputs"] == inputs and meter.fits(row["meta"]):
                data = self.store.get(key, row)
                if data is not None:
                    meter.apply(row["meta"])
                    return tree.unpack(self, json.loads(data), anchors)
        first = len(self.projected)
        nodes = list(super().render_scene(scene))
        try:
            data = encode(tree.pack(self, nodes, anchors, self.projected[first:]))
            self.store.put(key, "projection", inputs, data, meter.delta())
        except DECLINE:
            pass
        return nodes
