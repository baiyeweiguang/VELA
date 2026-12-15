"""Public Python exports and callbacks resolved by separately installed native wheels."""

import unittest
from importlib import import_module
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import vela
from vela.tools import bench


class PackageLayoutTests(unittest.TestCase):
    def test_public_exports(self):
        exports = {
            "audio.core.pcm": "AudioBuffer AudioOptions",
            "common.errors": "VelaError",
            "compiler": "Compiler compile_svg parse",
            "media.compile": "CompiledMedia VisualTiming compile_media",
            "media.export": "ExportReport export_assets export_html export_wav",
            "svg.model": "Document",
            "svg.serializer": "serialize",
            "syntax.formatting": "format_source",
            "syntax.parser": "Parser",
            "tools.importer": "import_svg",
            "tools.optimizer": "optimize",
            "vm.runtime": "Limits",
        }
        for path, names in exports.items():
            module = import_module("vela." + path)
            for name in names.split():
                with self.subTest(name=name):
                    self.assertIn(name, vela.__all__)
                    self.assertIs(getattr(vela, name), getattr(module, name))

    def test_native_callback_paths(self):
        # Native API versions 2 (VM) and 7 (3D) resolve these names at runtime.
        # In particular, exception types and sentinel values must be identical.
        callbacks = {
            "bytecode": ("vm.bytecode", "lower"),
            "geometry": ("space3d.core.geometry", "scalar vector"),
            "matrix": ("svg.matrix", "Matrix"),
            "model": ("common.errors", "VelaError"),
            "path_metrics": ("svg.path_metrics", "Path2D"),
            "rotation": ("common.rotation", "sincos"),
            "runtime": ("vm.runtime", "GLOBALS UNDEFINED UNSET Cell Closure Env Expr Jump "
                        "Native VelaError binding_names validate_seed"),
            "space": ("space3d.core.scene", "Scene canvas_size"),
            "spatial_motion": ("space3d.core.motion", "ColorTrack"),
            "std3d_extrude": ("space3d.extend.extrude", "_svg_rings"),
            "values": ("vm.values", "UNDEFINED"),
        }
        for path, (target, names) in callbacks.items():
            public, internal = import_module("vela." + path), import_module("vela." + target)
            for name in names.split():
                with self.subTest(module=path, name=name):
                    self.assertIs(getattr(public, name), getattr(internal, name))

    def test_benchmark_digest_includes_nested_sources_and_paths(self):
        with TemporaryDirectory() as tmp, patch.object(bench, "PACKAGE", Path(tmp)):
            source = Path(tmp, "audio", "extend", "api.py")
            source.parent.mkdir(parents=True)
            source.write_text("REVISION = 1")
            first = bench.provenance()["compiler_sha256"]
            source.write_text("REVISION = 2")
            second = bench.provenance()["compiler_sha256"]
            self.assertNotEqual(first, second)
            source.rename(source.with_name("graph.py"))
            self.assertNotEqual(second, bench.provenance()["compiler_sha256"])
