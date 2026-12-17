"""Resolve the native modeling library at link time, before any VELA code runs."""

import importlib.util
import sys
import unittest
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

from vela import Compiler, VelaError, compile_svg, format_source
from vela.incremental import IncrementalCompiler
from vela.space3d.backend import MODULE, load_backend

HEADER = "!vela 0.5;\n"
LIB = HEADER + 'import {box} from "std:3d";\nexport const shape=box();'
ENTRY = HEADER + "import {shape} from parts; svg data-n=$(shape.faces.length);"
NATIVE = importlib.util.find_spec(MODULE) is not None


class ModelingDependency(unittest.TestCase):
    def test_unused_and_empty_imports_require_native_at_link_time(self):
        for binding in ("", "box", "box as cube, sphere,"):
            src = HEADER + f'import {{{binding}}} from "std:3d";\nsvg;'
            for mode in ("auto", "python", "cpp"):
                with self.subTest(binding=binding, mode=mode), patch.dict(sys.modules, {MODULE: None}):
                    events = []
                    vm = Compiler(src, backend="python", backend3d=mode, on_step=lambda *a, events=events: events.append(a))
                    with self.assertRaises(VelaError) as caught:
                        vm.check()
                    error = caught.exception
                    self.assertEqual(error.code, "E_BACKEND")
                    self.assertEqual(error.offset, src.index('"std:3d"'))
                    self.assertIn("std:3d", str(error))
                    self.assertIn("pip install ./native", str(error))
                    self.assertEqual(events, [])

    def test_transitive_import_fails_at_the_dependency_even_on_a_warm_cache(self):
        with TemporaryDirectory() as cache:
            options = {"backend": "python", "backend3d": "auto", "modules": {"parts.vela": LIB}}
            if NATIVE:
                vm = IncrementalCompiler(ENTRY, cache, **options)
                self.assertIn(b'data-n="6"', vm.compile())
                vm.store.commit()
            with patch.dict(sys.modules, {MODULE: None}), self.assertRaises(VelaError) as caught:
                IncrementalCompiler(ENTRY, cache, **options).compile()
            error = caught.exception.diagnostic(ENTRY)
            self.assertEqual((error["code"], error["file"], error["line"]), ("E_BACKEND", "parts.vela", 2))

    def test_api_7_fails_even_for_an_empty_import(self):
        source = HEADER + 'import {} from "std:3d"; svg;'
        with (
            patch.dict(sys.modules, {MODULE: SimpleNamespace(API_VERSION=7)}),
            self.assertRaises(VelaError) as caught,
        ):
            compile_svg(source, backend="python", backend3d="auto")
        self.assertEqual(caught.exception.code, "E_BACKEND")
        self.assertEqual(caught.exception.offset, source.index('"std:3d"'))
        self.assertIn("API version mismatch. Expected version 8", str(caught.exception))

    def test_core_geometry_remains_standalone(self):
        source = HEADER + """
        svg "0 0 200 100" {
          !space3d {
            mesh $([[0,0,0],[1,0,0],[0,1,0]]) $([[0,1,2]]) fill=#369;
          }
          circle $(camera.project([0,0,0])[0]) 50 2;
        }"""
        with patch.dict(sys.modules, {MODULE: None}):
            svg = compile_svg(source, backend="python", backend3d="auto")
            self.assertIn(b"<path", svg)
            self.assertIn(b'cx="100"', svg)
            self.assertEqual(svg, compile_svg(source, backend="python", backend3d="python"))

    def test_empty_file_import_stays_invalid(self):
        with self.assertRaises(VelaError) as caught:
            compile_svg(HEADER + "import {} from parts; svg;", modules={"parts.vela": LIB})
        self.assertEqual(caught.exception.code, "E_IMPORT")

    @unittest.skipUnless(NATIVE, "native modeling library required")
    def test_standard_library_is_loaded_once_and_can_use_the_python_renderer(self):
        source = HEADER + """
        import {} from "std:3d";
        import {box as cube} from "std:3d";
        svg { !space3d { mesh ...(cube()) fill=#369; } }
        """
        for compact in (True, False):
            with self.subTest(compact=compact):
                vm = Compiler(format_source(source, compact=compact), backend="python", backend3d="python")
                with patch("vela.space3d.backend.load_backend", wraps=load_backend) as loader:
                    data = vm.compile()
                loader.assert_called_once()
                self.assertIn(b"<path", data)
                info = vm.manifest(data)["backend3d"]
                self.assertEqual((info["used"], info["stdlib"]), ("python", "cpp"))
