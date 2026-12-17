"""Execution and XML commit boundaries, with explicit file and Node.js capabilities."""

from __future__ import annotations

import hashlib
import math
import platform
import sys
from contextlib import contextmanager
from dataclasses import asdict, dataclass, field, replace
from itertools import count
from time import perf_counter
from types import SimpleNamespace
from weakref import WeakKeyDictionary, WeakValueDictionary

from .audio.core.mixer import audio_summary, mix_audio
from .audio.core.pcm import AudioOptions
from .audio.dependencies import AudioDependencies
from .audio.dispatch import emit_sound
from .audio.extend import api as stdaudio
from .common.errors import VelaError
from .common.sources import Sources
from .modules import DECLARATIONS, Module, Project
from .observation import Context, Observer
from .provenance import bindings, inspection
from .space3d.backend import Backend3D
from .space3d.core.projection import render
from .space3d.core.scene import Scene, SpaceContext
from .space3d.extend import api as std3d
from .svg.checks import validate_tree
from .svg.geometry_api import TransformContext
from .svg.model import SVG, XML, XMLNS, Attribute, Document, Element, Literal
from .svg.motion import Timeline, make_element, timeline
from .svg.output import finish_svg
from .svg.references import References
from .svg.serializer import ATTRIBUTE, _markup, serialize
from .svg.structure import declaration
from .syntax.lexer import Token, check_name
from .syntax.parser import VERSION, Parser
from .vm.backend import execution, select_backend
from .vm.numeric import try_call
from .vm.runtime import RANDOM_ALGORITHM, Cell, Jump, Runtime
from .vm.timing import bind_motion
from .vm.values import decimal

BACKEND = f"vela-interpreter/4 {platform.python_implementation()}/{platform.python_version()}"
TOP = {"xml": XML, "": SVG}


@dataclass
class Sink:
    nodes: list
    lexical: dict | None
    actual: dict
    root: bool
    visible: bool
    canvas: Element | None = None
    space: SpaceContext | None = None
    timeline: Timeline | None = None
    parent: Element | None = None
    events: list = field(default_factory=list)
    trace: tuple = ()
    observer: Observer | None = None
    context: Context | None = None

    def batch(self):
        return replace(self, nodes=[], events=[], visible=False)

    def expansion(self, fn, at, index, args):
        batch = self.batch()
        batch.trace = (*self.trace, (at, index, args))
        if self.observer is not None:
            batch.context = self.observer.enter(self.context, fn, at, index, args)
        return batch

    def iteration(self, at, index, env, names):
        return self.expansion(None, at, index, bindings(env, names))


def special(kind, target, value, at, root):
    if kind in ("comment", "pi", "cdata") and "\r" in value:
        raise VelaError(at, f"!{kind} cannot contain carriage returns", "E_XML")
    if kind == "comment" and ("--" in value or value.endswith("-")):
        raise VelaError(at, "XML comments cannot contain -- or end with -", "E_XML")
    if kind == "pi" and "?>" in value or kind == "cdata" and "]]>" in value:
        raise VelaError(at, f"!{kind} contains a forbidden closing delimiter", "E_XML")
    if root and (kind == "cdata" or kind == "text" and value.strip(" \n\t\r")):
        raise VelaError(at, "Only XML whitespace, comments and processing instructions are allowed outside the root", "E_XML")
    return Literal(kind, value, at, target)


def reconcile(node, parent):
    """Preserve template names under a caller with different prefix bindings."""
    actual = parent.copy()
    declared = set()
    required = {node.name.partition(":")[0] if ":" in node.name else "": node.namespace}
    for attr in node.attributes:
        if declaration(attr.name):
            prefix = attr.name.partition(":")[2]
            actual[prefix] = attr.value
            declared.add(prefix)
        elif ":" in attr.name:
            prefix = attr.name.split(":")[0]
            if required.setdefault(prefix, attr.namespace) != attr.namespace:
                raise VelaError(attr.offset, f"Conflicting namespace prefix {prefix}", "E_NAMESPACE")
    for prefix, uri in required.items():
        if actual.get(prefix, "") != uri:
            if prefix in declared:
                raise VelaError(node.offset, f"Conflicting namespace prefix {prefix}", "E_NAMESPACE")
            key = "xmlns" + (":" + prefix if prefix else "")
            node.attributes.append(Attribute(key, uri, node.offset, XMLNS))
            actual[prefix] = uri
    return actual


class Compiler(Runtime):
    # Both VM backends resolve extension calls through this compiler instance.
    extension_method = std3d.method
    bind_motion = bind_motion
    numeric_extensions = stdaudio.NUMERIC

    def invoke_extension(self, name, args, receiver, at):
        if name == "camera.project":
            return self.backend3d.model(self, name, args, at)
        if name.startswith("std:3d.") or name in std3d.CURVE_METHODS:
            return std3d.invoke(self, name, args, receiver, at)
        if name.startswith(("std:audio.", "audio[", "mdct[")) or name in ("mdct", "noise"):
            return stdaudio.invoke(self, name, args, at)
        if name == "std:image.read":
            from .image import read

            if len(args) != 1:
                raise VelaError(at, "read() expects one image path", "E_TYPE")
            return read(self, args[0], at)
        if name.startswith("js."):
            return self.node_bridge.call(name[3:], args, at)
        return super().invoke_extension(name, args, receiver, at)

    def __init__(
        self, source, *, strict_refs=False, limits=None, cancel=None, on_step=None, observe=None,
        seed=None, projection_digits=6, backend=None, backend3d=None, profile3d=False,
        optimization=0, visual_error=None, optimize_2d=False, strict_svg=False, svg_target="portable",
        audio=None, filename=None, modules=None, numeric=True, jobs=None, node=None,
    ):
        super().__init__(limits, cancel, seed)
        if type(projection_digits) is not int or not 0 <= projection_digits <= 6:
            raise ValueError("projection_digits must be an integer from 0 to 6")
        if type(optimization) is not int or optimization not in (0, 1, 2):
            raise ValueError("optimization must be 0, 1 or 2")
        if visual_error is not None:
            if optimization != 2:
                raise ValueError("--visual-error requires -O2")
            if type(visual_error) not in (int, float) or not 0 < visual_error <= sys.float_info.max:
                raise ValueError("visual_error must be a finite positive number")
        if type(optimize_2d) is not bool or (optimize_2d and not optimization):
            raise ValueError("--optimize-2d requires -O1 or -O2")
        if svg_target not in ("portable", "chromium"):
            raise ValueError("svg_target must be portable or chromium")
        if svg_target == "chromium" and (optimization != 2 or not optimize_2d):
            raise ValueError("--svg-target chromium requires -O2 --optimize-2d")
        if audio is not None and not isinstance(audio, AudioOptions):
            raise ValueError("audio must be an AudioOptions instance")
        self.waveforms = WeakValueDictionary()
        self.waveform_ids = count()
        self.audio_readers = WeakKeyDictionary()
        self.audio_options = audio or AudioOptions()
        self.globals["sampleRate"] = Cell(float(self.audio_options.sample_rate))
        self.audio_dependencies = None
        self.audio = None
        self.audio_events = []
        self.audio_event_count = self.audio_sample_count = 0
        self.numeric_cache = {}
        self.numeric_stats = {"batches": 0, "calls": 0, "vector_calls": 0}
        if type(numeric) is not bool:
            raise ValueError("numeric must be a boolean")
        self.numeric_enabled = numeric and cancel is None
        if self.numeric_enabled and on_step is None:
            self.numeric_call = try_call
        self.audio_cache = {}
        self.audio_stats = {"cache_hits": 0, "optimized_events": 0}
        self.svg_target = svg_target
        self.optimize_2d = optimize_2d
        self.optimization = optimization
        self.visual_error = (float(visual_error) if visual_error is not None
                             else 0.15 if optimization == 2 else None)
        self.projected = []
        self.panel_count = 0
        self.svg_stats = {
            "tracks": 0, "fitted_tracks": 0, "input_keys": 0, "output_keys": 0,
            "style_rules": 0, "style_bytes_saved": 0, "paths_2d": 0,
            "group_defs": 0, "group_uses": 0, "path_defs": 0, "path_uses": 0,
            "layer_defs": 0, "layer_uses": 0, "reuse_bytes_saved": 0, "reuse_gzip_bytes_saved": 0,
        }
        self.projection_digits = projection_digits
        self.vm = {"requested": select_backend(backend), "used": None}
        self.backend3d = Backend3D(backend3d, profile3d, jobs)
        self.source = source
        self.sources = Sources(str(filename or "main.vela"), source)
        self.modules = modules
        self.node_executable = node
        self.node_bridge = None
        self.js_modules = {}
        self.image_resources = {}
        self.module_graph = None
        self.source_bytes = 0
        self.named_source = filename is not None or modules is not None
        self.strict_refs = strict_refs
        self.strict_svg = strict_svg
        self.canvas = self.last_scene = self.active_scene = None
        self.on_step = on_step
        self.observer = Observer(observe, self.sources, self.audio_options.sample_rate) if observe is not None else None
        self.document = Document()
        self.references = References()
        self.origins = {}
        self.expansion_counts = None
        self.locations = {}
        self.root_count = self.node_count = self.byte_count = 0
        self.opaque = False
        self.version = VERSION
        self.camera = self.lens = None
        self.spatial_context = self.transform_context = self.sample = None
        self.motion_plans = {}

    @contextmanager
    def sampling_at(self, t, i, clock):
        previous = self.sample
        self.sample = t, i, clock
        try:
            yield
        finally:
            self.sample = previous

    def event(self, kind, name, at, **details):
        if self.on_step:
            if self.module_graph:
                details.update(self.sources.trace(at, details.get("calls", self.stack)))
            self.on_step(
                {
                    "kind": kind,
                    "name": name,
                    "offset": at,
                    **details,
                    "pending": sorted(self.references.pending),
                    "steps": self.steps,
                    "active_seed": self.active_seed,
                    "random_position": self.random_position,
                    "opaque": self.opaque,
                    "runtime_checked": False,
                },
                self.document,
            )

    def reserve(self, at, count):
        self.byte_count += count
        if self.byte_count > self.limits.output:
            raise self.exceeded(at, "output", self.byte_count)

    def svg_value(self, value, at):
        if isinstance(value, float) and math.isfinite(value):
            value = decimal(value)
        if not isinstance(value, str):
            raise VelaError(at, "SVG values must be strings or finite numbers", "E_SVG_VALUE")
        units = len(value) if value.isascii() else len(value.encode("utf-16-le", "surrogatepass")) // 2
        if units > self.limits.string:
            raise self.exceeded(at, "string", units)
        self.charge(at, 1 + len(value) // 64, 96)
        token = Token("string", value, at)
        token.check_xml()
        return token

    def _field_values(self, fields, env, drawing, signature):
        """Evaluate every expression exactly once, including superseded fields."""
        arg = 0
        for source, key, expr in fields:
            v = self.eval(expr, env)
            if source == "spread":
                if not isinstance(v, dict):
                    raise VelaError(expr.at, "Attribute spread requires a plain object", "E_TYPE")
                self.charge(expr.at, len(v), 96 * len(v))
                for key, value in v.items():
                    name = Token("word", key, expr.at)
                    check_name(name)
                    if drawing is not None:
                        drawing.record(key, "spread", expr.at, expr)
                    yield name, value, expr.at
            else:
                if drawing is not None:
                    if key is not None:
                        drawing.record(key.value, "named", key.offset, expr)
                    elif arg < len(signature):
                        drawing.record(signature[arg], "positional", expr.at, expr)
                        arg += 1
                yield key, v, expr.at

    def _snapshot_field(self, value, at):
        """Copy mutable data, leaving closures and immutable VM values intact."""
        # A mesh or material may contain aliases or cycles. Visit each container
        # once per field, without recursing through user-controlled data.
        copies = {}
        pending = []

        def capture(item):
            if type(item) not in (list, dict):
                return item
            identity = id(item)
            if identity not in copies:
                self.charge(at, 1 + len(item), 96 + len(item) * (8 if type(item) is list else 48))
                copies[identity] = item.copy()
                pending.append((item, copies[identity]))
            return copies[identity]

        result = capture(value)
        while pending:
            source, dest = pending.pop()
            items = enumerate(source) if type(source) is list else source.items()
            for key, child in items:
                if type(child) in (list, dict):
                    dest[key] = capture(child)
        return result

    def fields(self, fields, env, *, capture=None, drawing=None, signature=()):
        """Capture fields as read. Consumers validate and sample only the winners.

        Positional arguments precede all names. Replacing a dict entry keeps its
        original slot but replaces both the name and value source locations.
        """
        named = {}
        for key, value, at in self._field_values(fields, env, drawing, signature):
            if key is not None:
                if key.value in named and declaration(key.value):
                    raise key.error(f"Duplicate declaration of {key.value}", "E_NAMESPACE")
                if capture is not None:
                    value = capture(key.value, value, at)
            if type(value) in (list, dict):
                value = self._snapshot_field(value, at)
            if key is None:
                yield None, value, at
            else:
                named[key.value] = key, value, at
        yield from named.values()

    def reserve_head(self, node):
        self.reserve(node.offset, len(node.name.encode()) + 3)
        for a in node.attributes:
            self.reserve(
                a.offset, len(a.name.encode()) + len(a.value.translate(ATTRIBUTE).encode()) + 4
            )

    def head(self, tag, fields, env, sink):
        node, scope, motion = make_element(self, tag, fields, env, sink)
        actual = reconcile(node, sink.actual)
        if sink.root and (node.namespace, node.local) != (SVG, "svg"):
            raise tag.error("Expected an svg root element in the SVG namespace", "E_XML")
        self.reserve_head(node)
        # Generated transform tracks are present even for a source leaf.
        for child in node.children:
            self.count_node(child.offset)
            self.reserve_head(child)
            self.origins[id(child)] = tuple(self.stack)
        return node, scope, actual, motion

    def register(self, node, complete=True):
        if not isinstance(node, Element):
            return
        before = set(self.references.pending) if self.on_step else None
        stack = [node]
        while stack:
            item = stack.pop()
            if isinstance(item, Element):
                self.references.register(item)
                if complete:
                    self.references.close(item)
                    stack.extend(reversed(item.children))
        if before is not None:
            for ref in sorted(self.references.pending.keys() - before):
                self.event("reference_pending", ref, self.references.pending[ref])

    def validate_roots(self, sink, nodes, at):
        if sink.root and sink.visible:
            count = sum(isinstance(n, Element) for n in nodes)
            if self.root_count + count > 1:
                raise VelaError(at, "A document can have only one root element", "E_XML")
            self.root_count += count

    def commit(self, sink, batch, name, at):
        if batch.nodes:
            self.validate_roots(sink, batch.nodes, at)
            sink.nodes.extend(batch.nodes)
        sink.events.extend(batch.events)
        if batch.nodes and sink.visible:
            for child in batch.nodes:
                self.register(child)
            self.event("node", name, at)
        # Scene projection also commits a batch, but does not enter a new scope.
        if batch.context is not sink.context:
            self.observer.commit(batch)

    def expand(self, fn, env, sink, at):
        batch = sink.expansion(fn, at, None, bindings(env, env))
        batch.lexical = fn.scope if fn.scope is not None else TOP
        if batch.space is not None:
            # Repeated calls at the same source location are distinct assemblies.
            batch.space = replace(batch.space, scopes=batch.space.scopes + (object(),))
        try:
            self.execute(fn.body, env, batch)
        except Jump as jump:
            if jump.kind != "return":
                raise VelaError(at, "Control flow cannot cross a macro boundary", "E_CONTROL_FLOW")
        self.commit(sink, batch, fn.name, at)

    def count_node(self, at):
        self.charge(at, size=320 + len(self.stack) * 8)
        self.node_count += 1
        if self.node_count > self.limits.nodes:
            raise self.exceeded(at, "nodes", self.node_count)

    def render_scene(self, scene):
        return render(self, scene)

    def project(self, stmt, env, sink):
        if sink.canvas is None:
            raise VelaError(stmt.at, "!space3d must be a direct child of the root svg", "E_3D")
        timings = self.backend3d.timings
        start = perf_counter() if timings else 0
        scene = Scene(
            self.camera, self.lens, sink.canvas, stmt.at, sink.timeline,
            native=self.backend3d.ensure(stmt.at),
        )
        batch = sink.batch()
        batch.space = SpaceContext(scene)
        control = None
        self.active_scene = scene
        self.spatial_context = batch.space
        try:
            fields, body = stmt.args
            if fields:
                scene.configure_header(self, fields, env)
            self.execute(body, env, batch)
        except Jump as jump:
            control = jump
        finally:
            self.active_scene = None
            self.spatial_context = None
        if timings:
            timings["collect"] += perf_counter() - start
            # Refinement can schedule several kernel batches. Include the
            # scheduling, track assembly and strict validation exactly once.
            kernel_before = timings["pack"] + timings["kernel"] + timings["unpack"]
            start = perf_counter()
        if scene.mesh_cache is not None and scene.mesh_cache.hits:
            stats = self.backend3d.counters
            stats["topology_hits"] = stats.get("topology_hits", 0) + scene.mesh_cache.hits
            stats["vertex_hits"] = stats.get("vertex_hits", 0) + scene.mesh_cache.shared
        nodes = self.render_scene(scene)
        if self.strict_svg:
            nodes = list(nodes)
            validate_tree(self, nodes)
        for node in nodes:
            before = len(node.attributes)
            reconcile(node, sink.actual)
            for attr in node.attributes[before:]:
                self.reserve(attr.offset, len(attr.name) + len(attr.value) + 4)
            batch.nodes.append(node)
        self.camera, self.lens = scene.camera, scene.lens
        self.last_scene = SimpleNamespace(camera=scene.camera, lens=scene.lens, viewport=scene.viewport)
        self.commit(sink, batch, "!space3d", stmt.at)
        if timings:
            kernel_after = timings["pack"] + timings["kernel"] + timings["unpack"]
            timings["assemble"] += perf_counter() - start - (kernel_after - kernel_before)
        if control:
            raise control

    def emit(self, stmt, env, sink):
        at, args = stmt.at, stmt.args
        if stmt.kind == "literal":
            name = "!" + args[0]
        elif stmt.kind == "space":
            name = "!space3d"
        else:
            name = args[0].value
        try:
            if stmt.kind == "setting" and name == "!sound":
                if sink.root or sink.space is not None:
                    raise VelaError(at, "!sound must be inside 2D SVG content", "E_AUDIO_CONTEXT")
                emit_sound(self, stmt, env, sink)
                return
            if stmt.kind == "setting" and name == "!timeline":
                if sink.root or sink.space is not None:
                    raise VelaError(at, "!timeline must be inside 2D SVG content", "E_TIMELINE")
                clock = timeline(self, args[1], env)
                yield self.execute_block(args[2], env, replace(sink, timeline=clock))
                return
            if sink.space is not None:
                sink.space.emit(self, stmt, env, sink)
                return
            if stmt.kind == "space":
                self.project(stmt, env, sink)
                return
            if stmt.kind == "setting":
                raise VelaError(at, f"Declare {name} inside !space3d", "E_3D")
            self.count_node(at)
            if stmt.kind == "literal":
                kind, target, value = args
                v = self.svg_value(self.eval(value, env), value.at)
                node = special(kind, target, v.value, at, sink.root)
                self.reserve(
                    at, len((v.value if sink.root and kind == "text" else _markup(node)).encode())
                )
                children = None
            else:
                tag, fields, children = args
                node, scope, actual, motion = self.head(tag, fields, env, sink)
            self.validate_roots(sink, [node], at)
            calls = tuple(self.stack)
            self.origins[id(node)] = calls
            self.locations[at] = (name, at, calls)
            if isinstance(node, Element):
                for attr in node.attributes:
                    self.locations[attr.offset] = (name, at, calls)
            sink.nodes.append(node)
            if sink.visible:
                self.register(node, complete=False)
                if isinstance(node, Element):
                    for child in node.children:
                        self.register(child)
            if children is not None:
                failed = False
                previous = self.transform_context
                try:
                    canvas = node if sink.root else None
                    if sink.root:
                        self.canvas = node
                    self.transform_context = TransformContext(previous, node, motion)
                    yield self.execute_block(
                        children,
                        env,
                        Sink(
                            node.children,
                            scope,
                            actual,
                            False,
                            sink.visible,
                            canvas,
                            timeline=sink.timeline,
                            parent=node,
                            events=sink.events,
                            trace=sink.trace,
                            observer=sink.observer,
                            context=sink.context,
                        ),
                    )
                except VelaError:
                    failed = True
                    raise
                finally:
                    self.transform_context = previous
                    if sink.root:
                        self.canvas = None
                    # Never mask a more precise diagnostic raised by a child.
                    if node.children and not failed:
                        self.reserve(at, len(name.encode()) + 2)
                if sink.visible:
                    self.references.close(node)
            elif isinstance(node, Element) and node.children:
                self.reserve(at, len(name.encode()) + 2)
            if sink.visible:
                self.event("node", name, at)
        except VelaError as exc:
            if not exc.origin:
                exc.origin = (name, at)
            self.capture(exc, env)
            raise

    @property
    def warnings(self):
        refs = self.references
        issues = [(offset, f"Duplicate ID {name!r}") for name, offset in refs.duplicates]
        issues.extend((offset, f"Unresolved reference #{name}") for name, offset in refs.pending.items())
        results = []
        for offset, message in issues:
            error = VelaError(offset, message, "E_REFERENCE")
            if offset in self.locations:
                name, at, error.stack = self.locations[offset]
                error.origin = (name, at)
            results.append(self.locate_error(error))
        return results

    def locate_error(self, error):
        if self.named_source or len(self.sources.files) > 1:
            self.sources.attach(error)
        return error

    def scope(self, block, parent):
        # Both VMs use this hook. A module has its own top-level environment
        # whose only parent is the standard library.
        if not isinstance(parent, Module):
            return super().scope(block, parent)
        env = super().scope(block, self.globals)
        for alias, builtin in parent.builtins.items():
            env[alias] = Cell(builtin)
        for alias, (dep, name) in parent.bindings.items():
            env[alias] = Cell(dep.env[name].value)
        parent.env = env
        return env

    def check(self):
        """Validate an entry document or a library with no SVG root."""
        return self._run(check=True)

    def execute_library(self, unit, sink):
        self.execute(unit.block, unit, sink)

    def initialize_modules(self, program, library):
        """Execute linked declarations in dependency order, before the first visual."""
        self.initializing_module = True
        try:
            parent = self.globals
            if self.module_graph:
                for dep in self.module_graph.order[:-1]:
                    self.execute_library(dep, Sink([], None, TOP, True, False))
                    self.event("module", dep.path, dep.source.base)
                parent = self.module_graph.entry
            if library:
                self.execute(program, parent, Sink([], None, TOP, True, False))
            return parent
        finally:
            self.initializing_module = False

    def compile(self, *, svg_only=False):
        return self._run(check=False, svg_only=svg_only)

    def _run(self, *, check, svg_only=False):
        # Computation (expressions and function calls) still uses recursion.
        # Only CPython 3.11+ has heap frames for these nested calls.
        previous = sys.getrecursionlimit()
        if sys.implementation.name == "cpython" and sys.version_info >= (3, 11):
            sys.setrecursionlimit(max(previous, 8192))
        try:
            with execution(self):
                if (self.observer is not None and self.vm["used"] == "cpp"
                        and not self.vm["capabilities"]["loop_context"]):
                    raise VelaError(0, "Observation requires native loop context. Update the VM or use Python", "E_BACKEND")
                return self._compile(check, svg_only and self.on_step is None)
        except VelaError as exc:
            self.locate_error(exc)
            # A failed compile has no output manifest. Retain enough information
            # to reproduce the failing execution, even with an automatic seed.
            if self.random_calls:
                exc.seed = self.seed
            raise
        finally:
            self.audio_dependencies = None
            self.motion_plans.clear()
            if self.observer is not None:
                self.observer.clear()
            self.backend3d.pool = None
            if previous != sys.getrecursionlimit():
                sys.setrecursionlimit(previous)
            if self.node_bridge is not None:
                self.node_bridge.close()
                self.node_bridge = None

    def _compile(self, check, svg_only):
        self.source_bytes = len(self.source.encode("utf-8", "surrogatepass"))
        if self.source_bytes > self.limits.source_bytes:
            raise self.exceeded(0, "source_bytes", self.source_bytes)
        self.charge(0, 0, len(self.source) * 4)
        parser = Parser(self.source)
        program = parser.parse()
        self.version = parser.version
        if svg_only:
            self.audio_dependencies = AudioDependencies(program)
        self.opaque = bool(program.code and program.code[0].kind == "raw")
        library = bool(parser.exports) and all(s.kind in DECLARATIONS for s in program.code)
        if parser.imports:
            self.module_graph = Project(self.sources, self.modules, parser, program)
            self.module_graph.link(self)
        if self.observer is not None:
            self.observer.index(program, self.module_graph)
        self.event("syntax", "", 0)
        try:
            if self.opaque:
                raw = program.code[0]
                if self.strict_svg:
                    raise VelaError(raw.at, "Structured SVG validation is unavailable for whole-document !raw-svg", "E_SVG_VALUE")
                self.document.nodes.append(Literal("raw-svg", raw.args[0], raw.at))
            else:
                parent = self.globals
                if self.module_graph or library:
                    parent = self.initialize_modules(program, library)
                if library:
                    if check:
                        return b""
                    raise VelaError(0, "Library files have no canvas. Compile the entry file that imports this library", "E_MODULE")
                self.execute(
                    program, parent,
                    Sink(self.document.nodes, None, {"xml": XML}, True, True, events=self.audio_events,
                         observer=self.observer),
                )
                if self.root_count != 1:
                    raise VelaError(len(self.source), "Missing svg root element", "E_XML")
                if self.panel_count:
                    for name,at in self.references.duplicates:
                        if name.startswith("__vela_plane_"):
                            raise VelaError(at,f"ID {name!r} conflicts with an internal plane reference","E_REFERENCE")
                if self.strict_refs and self.warnings:
                    raise self.warnings[0]
                if self.projected or self.optimize_2d:
                    root = next(n for n in self.document.nodes if isinstance(n, Element))
                    finish_svg(self, root)
                    if self.strict_svg and self.optimize_2d:
                        validate_tree(self, self.document.nodes)
            output = serialize(self.document)
            if len(output) > self.limits.output:
                raise self.exceeded(len(self.source), "output", len(output))
            audio_summary(self, self.audio_events)
            if not svg_only:
                self.audio = mix_audio(self, self.audio_events)
            self.audio_cache.clear()
            self.numeric_cache.clear()
            self.event("document", "", len(self.source))
            return output
        except RecursionError:
            raise VelaError(len(self.source), "Interpreter nesting limit exceeded", "E_BUDGET") from None

    def origin(self, at, calls):
        if self.module_graph:
            return self.sources.trace(at, calls)
        return {"offset": at, "calls": calls}

    def manifest(self, output):
        origins = []
        elements = []
        stack = list(reversed(self.document.nodes))
        while stack:
            node = stack.pop()
            name = node.name if isinstance(node, Element) else "!" + node.kind
            origins.append(
                {"name": name, **self.origin(node.offset, self.origins.get(id(node), ()))}
            )
            if isinstance(node, Element):
                elements.append(node)
                stack.extend(reversed(node.children))
        return {
            "inspection": inspection(self, elements),
            "syntax": self.version,
            "numeric": {"enabled": self.numeric_enabled, **self.numeric_stats},
            "audio": {
                **self.audio_stats,
                "events": [
                    {
                        "index": event.index, "track": event.track, **self.origin(event.at, event.calls),
                        "start_frame": event.start, "frames": event.frames, "channels": event.channels,
                    }
                    for event in self.audio_events
                ],
            },
            "strict_svg": self.strict_svg,
            "projection_digits": self.projection_digits,
            "svg_optimization": {
                "level": self.optimization, "visual_error": self.visual_error,
                "optimize_2d": self.optimize_2d, "svg_target": self.svg_target, **self.svg_stats,
            },
            "backend": BACKEND if self.vm["used"] != "cpp" else f"vela-cpp-vm/{self.vm['version']}",
            "vm": self.vm.copy(),
            "backend3d": self.backend3d.manifest(),
            "platform": platform.platform(),
            "serialization": "opaque" if self.opaque else "XML 1.0 / UTF-8 / compact",
            "step_version": 2,
            "limits": asdict(self.limits),
            "budget_used": {
                "source_bytes": self.source_bytes,
                "modules": len(self.sources.files) - 1 + len(self.js_modules),
                "module_depth": self.module_graph.entry.depth - 1 if self.module_graph else 0,
                "steps": self.steps, "allocation": self.allocated,
                "nodes": self.node_count, "output": len(output),
                "audio_events": self.audio_event_count, "audio_samples": self.audio_sample_count,
                "audio_frames": self.audio.frames if self.audio else 0,
            },
            "steps": self.steps,
            "seed": self.seed,
            "active_seed": self.active_seed,
            "random_position": self.random_position,
            "random_algorithm": RANDOM_ALGORITHM,
            "random_calls": self.random_calls,
            "source_sha256": hashlib.sha256(self.source.encode()).hexdigest(),
            **(self.module_graph.manifest() if self.module_graph else {}),
            "output_sha256": hashlib.sha256(output).hexdigest(),
            "output_bytes": len(output),
            "opaque": self.opaque,
            "runtime_checked": False,
            "origins": origins,
            "pending": sorted(self.references.pending),
            "duplicates": (
                [{"name": name, **self.sources.position(at)} for name, at in self.references.duplicates]
                if self.module_graph else self.references.duplicates
            ),
        }


def compile_svg(source, **options):
    return Compiler(source, **options).compile(svg_only=True)


def parse(source, **options):
    compiler = Compiler(source, **options)
    compiler.compile()
    return compiler.document
