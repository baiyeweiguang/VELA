"""Public Python API and Rust compiler delivered by one wheel."""

import subprocess
import sys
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
            "audio": "AudioBuffer AudioOptions",
            "common.errors": "VelaError",
            "compiler": "Compiler compile_svg parse",
            "modules": "FileModules",
            "observation": "Expansion",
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

    def test_rust_core_with_audio_and_modeling(self):
        source = """vela! 0.7;
        import {box} from "std:3d";
        import {sine,pcm} from "std:audio";
        import * as d from "std:3d"; svg! "0 0 64 64" {
          d.scene! { d.mesh! $(box()) $({fill:"navy"}); }
          sound! $(pcm(5ms,sine(440)));
        }"""
        media = vela.compile_media(source)
        self.assertIn(b"<path", media.svg)
        self.assertEqual(media.audio.frames, 240)
        self.assertTrue(any(media.audio.pcm))
        self.assertEqual(media.manifest["vm"]["used"], "rust")
        self.assertEqual(media.manifest["backend3d"]["used"], "rust")
        self.assertEqual(media.svg, vela.compile_svg(source))

    def test_module_entry_point_shares_rust_compiler(self):
        source = 'vela! 0.7; import {dot} from "std:3d"; svg! { circle! $(dot([1,2,3],[4,5,6])) 1 2; }'
        with TemporaryDirectory() as directory:
            output = subprocess.check_output(
                [sys.executable, "-m", "vela", "export", "-"],
                input=source.encode(), cwd=directory,
            )
        self.assertEqual(output, vela.compile_svg(source))
        self.assertIn(b'cx="32"', output)
        self.assertEqual(output, vela.compile_svg(source.replace("0.7", "0.5")))

    def test_compiler_digest_includes_nested_sources_and_paths(self):
        with TemporaryDirectory() as tmp, patch.object(metadata, "PACKAGE", Path(tmp)):
            source = Path(tmp, "media", "compile.py")
            source.parent.mkdir(parents=True)
            source.write_text("REVISION = 1")
            first = metadata.provenance()["compiler_sha256"]
            source.write_text("REVISION = 2")
            second = metadata.provenance()["compiler_sha256"]
            self.assertNotEqual(first, second)
            source.rename(source.with_name("export.py"))
            self.assertNotEqual(second, metadata.provenance()["compiler_sha256"])
