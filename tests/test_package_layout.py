"""Public Python exports and callbacks resolved by separately installed native wheels."""

import unittest
from importlib import import_module
from importlib.util import find_spec
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import vela
from vela.tools import metadata


class PackageLayoutTests(unittest.TestCase):
    def test_evaluations_are_outside_the_compiler_package(self):
        self.assertIsNone(find_spec("vela.tools.bench"))
        self.assertIsNone(find_spec("vela.tools.generation"))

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

    @unittest.skipUnless(find_spec("_vela_nativevm") and find_spec("_vela_native3d"),
                         "optional native extensions")
    def test_vm_with_pre_vector_compiler(self):
        # Earlier Python builds using the same VM API have no vector counter.
        src = '!vela 0.5; import {dot} from "std:3d"; svg { circle $(dot([1,2,3],[4,5,6])) 1 2; }'
        vm = vela.Compiler(src, backend="cpp", optimization=1)
        del vm.numeric_stats["vector_calls"]
        self.assertEqual(vm.compile(), vela.compile_svg(src, backend="python", numeric=False))
        self.assertEqual(vm.backend3d.counters["model_calls"], 1)
        self.assertNotIn("vector_calls", vm.numeric_stats)

    def test_compiler_digest_includes_nested_sources_and_paths(self):
        with TemporaryDirectory() as tmp, patch.object(metadata, "PACKAGE", Path(tmp)):
            source = Path(tmp, "audio", "extend", "api.py")
            source.parent.mkdir(parents=True)
            source.write_text("REVISION = 1")
            first = metadata.provenance()["compiler_sha256"]
            source.write_text("REVISION = 2")
            second = metadata.provenance()["compiler_sha256"]
            self.assertNotEqual(first, second)
            source.rename(source.with_name("graph.py"))
            self.assertNotEqual(second, metadata.provenance()["compiler_sha256"])
