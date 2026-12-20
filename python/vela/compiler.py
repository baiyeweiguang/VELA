"""Public Python API to one native VELA compilation."""

from __future__ import annotations

import json
import sys
import warnings
from collections.abc import Mapping
from dataclasses import asdict
from types import SimpleNamespace

from . import _core
from .audio import AudioBuffer, AudioOptions
from .common.errors import VelaError, from_native
from .common.sources import Sources
from .modules import FileModules
from .observation import Observer
from .svg.model import Document, event_rows, from_rows
from .svg.references import References
from .vm.runtime import Limits, validate_seed


class Compiler:
    """Compile one source and expose the evaluated document, audio and manifest."""

    def __init__(
        self, source, *, strict_refs=False, limits=None, cancel=None, on_step=None, observe=None,
        seed=None, projection_digits=6, backend=None, backend3d=None, profile3d=False,
        optimization=0, visual_error=None, optimize_2d=False, strict_svg=False, svg_target="portable",
        audio=None, filename=None, modules=None, numeric=True, jobs=None, node=None, params=None,
        baseline=None, max_verification_steps=None,
    ):
        for name, value in (("backend", backend), ("backend3d", backend3d)):
            if value not in (None, "auto", "rust", "python"):
                raise ValueError(f"{name} must be auto, python or rust")
            if value == "python":
                warnings.warn(f"{name}='python' is deprecated. Compilation uses Rust.",
                              DeprecationWarning, stacklevel=2)
        self.limits = limits or Limits()
        self.cancel = cancel
        self.seed = None if seed is None else validate_seed(seed)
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
        if type(numeric) is not bool:
            raise ValueError("numeric must be a boolean")
        if jobs is not None and (type(jobs) is not int or not 1 <= jobs <= 64):
            raise ValueError("jobs must be an integer from 1 to 64")
        if not isinstance(source, str):
            raise TypeError("source must be a string")
        if modules is not None and not isinstance(modules, (FileModules, Mapping)):
            raise TypeError("modules must be a mapping or a FileModules instance")
        self.source = source
        self.named_source = filename is not None or modules is not None
        if isinstance(modules, FileModules):
            filename = modules.entry
        self.filename = str(filename or "main.vela")
        self.sources = Sources(self.filename, source)
        self.modules = modules
        self.audio_options = audio or AudioOptions()
        self.audio = None
        self.audio_events = []
        self.document = Document()
        self.references = References()
        self.module_graph = None
        self.warnings = []
        self.opaque = False
        self.version = _core.VERSION
        self.on_step = on_step
        self.observer = Observer(observe, self.sources, self.audio_options.sample_rate) if observe is not None else None
        self.strict_svg, self.strict_refs = strict_svg, strict_refs
        self.projection_digits = projection_digits
        self.optimization, self.optimize_2d, self.svg_target = optimization, optimize_2d, svg_target
        self.visual_error = visual_error if visual_error is not None else 0.15 if optimization == 2 else None
        self.numeric_enabled = numeric and cancel is None
        self._manifest = {}
        self.audio_event_count = self.audio_sample_count = 0
        self.source_bytes = self.byte_count = self.steps = self.allocated = self.node_count = 0
        self._options = {
            "limits": {k: min(v, 2 * sys.maxsize + 1) for k, v in asdict(self.limits).items()
                       if k != "steps" or v is not None},
            "seed": self.seed, "strict_refs": strict_refs,
            "strict_svg": strict_svg, "projection_digits": projection_digits, "optimization": optimization,
            "optimize_2d": optimize_2d, "svg_target": svg_target, "visual_error": self.visual_error,
            "numeric": self.numeric_enabled, "filename": self.filename, "profile3d": bool(profile3d),
            "sample_rate": self.audio_options.sample_rate, "tracks": self.audio_options.tracks,
            "clip": self.audio_options.clip,
        }
        if baseline is not None:
            if not isinstance(baseline, Mapping):
                raise TypeError("baseline must be a manifest or verification lock")
            self._options["baseline"] = dict(baseline)
        if max_verification_steps is not None:
            if type(max_verification_steps) is not int or not 0 < max_verification_steps < 2**63:
                raise ValueError("max_verification_steps must be a positive integer")
            self._options["verification_steps"] = max_verification_steps
        if params is not None:
            if not isinstance(params, Mapping) or any(
                not isinstance(k, str) or type(v) not in (float, int) for k, v in params.items()
            ):
                raise TypeError("params must map file parameter names to numbers")
            if any(not -sys.float_info.max <= v <= sys.float_info.max for v in params.values()):
                raise ValueError("params must be finite")
            self._options["params"] = dict(params)
        if node is not None:
            self._options["node"] = str(node)
        if jobs is not None:
            self._options["jobs"] = jobs
        if isinstance(modules, FileModules):
            self._options.update(module_root=str(modules.root), outputs=list(map(str, modules.outputs)))
        elif modules is not None:
            self._options.update(modules=dict(modules), modules_enabled=True)

    def _step(self, payload):
        event = json.loads(payload)
        rows = list(event_rows(event.pop("nodes")))
        self.document.nodes[:] = from_rows(rows, self.sources.bases).nodes
        event.setdefault("opaque", self.opaque)
        self.on_step(event, self.document)

    def _run(self, *, check=False, svg_only=False, full=True):
        settings = json.dumps(dict(self._options, check=check, svg_only=svg_only))
        try:
            packet = _core.run(self.source, settings, self.cancel, self._step if self.on_step else None,
                               self.observer, full)
        except UnicodeEncodeError as error:
            raise VelaError(error.start, "Invalid Unicode in source", "E_XML") from None
        finally:
            if self.observer is not None:
                self.observer.clear()
        data = json.loads(packet["metadata"])
        for name, text in packet.get("sources", ())[1:]:
            self.sources.add(name, text, None)
        context = self.sources if self.named_source or len(self.sources.files) > 1 else None
        if full:
            self.document.nodes[:] = from_rows(packet["nodes"], self.sources.bases).nodes
            self._manifest = data["manifest"]
            self._delivery = packet.get("delivery")
            self._svg = packet["svg"]
            self.byte_count = len(self._svg)
            for name, _, attrs, *_ in packet["nodes"]:
                if not name.startswith("!"):
                    self.references.ids.update(v for k, v, _ in attrs if k in ("id", "xml:id"))
            self.references.pending = dict.fromkeys(self._manifest.get("pending", ()), 0)
            self.references.duplicates = list(map(tuple, self._manifest.get("duplicates", ())))
            if len(self.sources.files) > 1 or self._manifest.get("javascript"):
                self.module_graph = self.sources
            self.timing = data["timing"]
            self.opaque = self._manifest.get("opaque", False)
            self.vm = self._manifest.get("vm", {})
            self.backend3d = SimpleNamespace(**{"timings": None, **self._manifest.get("backend3d", {})})
            stats = data["stats"]
            self.warnings = [from_native(w, sources=context) for w in stats.pop("warnings")]
            self.audio_events = [
                SimpleNamespace(**event, pcm=memoryview(pcm).cast("f") if pcm is not None else None)
                for event, pcm in zip(stats.pop("audio_events"), packet["samples"])
            ]
            self.__dict__.update(stats)
            self.audio_stats = self._manifest.get("audio", {})
            self.numeric_stats = self._manifest.get("numeric", {})
            if packet["pcm"]:
                pcm = packet["pcm"]
                self.audio = AudioBuffer(self.audio_options.sample_rate, 2, len(pcm) // 8, pcm)
            if "pending" in packet:
                self.store.pending = packet["pending"]
                self.store.stats.clear()
                self.store.stats.update(self.cache_stats)
        if "error" in data:
            raise from_native(data["error"], sources=context, diagnostic=data["diagnostic"])
        for message in data.get("verification_warnings", ()):
            warnings.warn(f"W_VERIFY_UNKNOWN {message}", RuntimeWarning, stacklevel=3)
        return packet["svg"]

    def check(self):
        """Validate a visual program or an exported library."""
        return self._run(check=True)

    def compile(self, *, svg_only=False):
        return self._run(svg_only=svg_only)

    def manifest(self, output):
        return dict(self._manifest)


def compile_svg(source, **options):
    return Compiler(source, **options)._run(svg_only=True, full=False)


def parse(source, **options):
    compiler = Compiler(source, **options)
    compiler.compile()
    return compiler.document
