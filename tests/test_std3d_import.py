"""Resolve the built-in modeling library when linking a VELA program."""

import unittest
from tempfile import TemporaryDirectory

from vela import Compiler, Limits, VelaError, compile_svg, format_source
from vela.incremental import IncrementalCompiler

HEADER = "vela! 0.5;\n"
LIB = HEADER + 'import {box} from "std:3d";\nexport const shape=box();'
ENTRY = HEADER + "import {shape} from parts; svg! data-n=$(shape.faces.length);"


class ModelingDependency(unittest.TestCase):
    def test_unused_and_empty_imports_require_no_files(self):
        for binding in ("", "box", "box as cube, sphere,"):
            source = HEADER + f'import {{{binding}}} from "std:3d";\nsvg!;'
            with self.subTest(binding=binding):
                vm = Compiler(source, limits=Limits(modules=0, module_depth=0))
                data = vm.check()
                self.assertEqual(data, compile_svg(HEADER + "svg!;"))
                self.assertEqual(vm.manifest(data)["budget_used"]["modules"], 0)

    def test_transitive_invalid_import_fails_before_replay(self):
        with TemporaryDirectory() as cache:
            vm = IncrementalCompiler(ENTRY, cache, modules={"parts.vela": LIB})
            self.assertIn(b'data-n="6"', vm.compile())
            vm.store.commit()
            broken = LIB.replace("{box}", "{missing as box}")
            with self.assertRaises(VelaError) as caught:
                IncrementalCompiler(ENTRY, cache, modules={"parts.vela": broken}).compile()
            error = caught.exception.diagnostic(ENTRY)
            self.assertEqual((error["code"], error["file"], error["line"]), ("E_EXPORT", "parts.vela", 2))
            self.assertEqual(error["offset"], broken.index("missing"))

    def test_link_errors_precede_initialization(self):
        source = HEADER + 'import {notAFunction} from "std:3d"; const a=missing(); svg!;'
        with self.assertRaises(VelaError) as caught:
            compile_svg(source)
        self.assertEqual(caught.exception.code, "E_EXPORT")
        self.assertEqual(caught.exception.offset, source.index("notAFunction"))

    def test_core_geometry_remains_standalone(self):
        source = HEADER + """
        import * as d from "std:3d";
        svg! "0 0 200 100" {
          d.scene! {
            d.mesh! $({vertices:[[0,0,0],[1,0,0],[0,1,0]],faces:[[0,1,2]],fill:"#369"});
          }
          circle! $(d.project({},[0,0,0])[0]) 50 2;
        }"""
        svg = compile_svg(source)
        self.assertIn(b"<path", svg)
        self.assertIn(b'cx="100"', svg)

    def test_empty_file_import_stays_invalid(self):
        with self.assertRaises(VelaError) as caught:
            compile_svg(HEADER + "import {} from parts; svg!;", modules={"parts.vela": LIB})
        self.assertEqual(caught.exception.code, "E_IMPORT")

    def test_multiple_bindings_refer_to_the_same_rust_function(self):
        source = HEADER + """
        import {} from "std:3d";
        import {box as cube} from "std:3d";
        import {box} from "std:3d";
        import * as d from "std:3d";
        svg! data-same=$(String(cube===box)) { d.scene! { d.mesh! $(cube()) $({fill:"#369"}); } }
        """
        for compact in (True, False):
            with self.subTest(compact=compact):
                vm = Compiler(format_source(source, compact=compact))
                data = vm.compile()
                self.assertIn(b"<path", data)
                self.assertIn(b'data-same="true"', data)
                self.assertEqual(vm.manifest(data)["backend3d"]["used"], "rust")
