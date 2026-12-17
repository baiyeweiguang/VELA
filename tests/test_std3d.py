"""Public module boundary, geometry value semantics and logical mesh edges."""

import json
import unittest
from tempfile import TemporaryDirectory
from unittest.mock import patch
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, format_source
from vela.incremental import IncrementalCompiler

from .test_modules import BACKENDS, HEADER
from .test_native3d import NATIVE


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class StandardModuleTests(unittest.TestCase):
    def test_immutable_opt_in_and_no_file_capability(self):
        src = HEADER + """import {box as cube} from "std:3d";
        import {box} from 'std:3d';
        svg data-same=$(String(cube===box)) data-corner=$(cube(3).vertices[0].join());"""
        expected = compile_svg(HEADER + 'svg data-same=true data-corner="-1.5,-1.5,-1.5";')
        for backend in BACKENDS:
            for program in (src, format_source(src, compact=True)):
                vm = Compiler(program, limits=Limits(modules=0, module_depth=0), backend=backend)
                self.assertEqual(vm.compile(), expected)
                self.assertEqual(len(vm.sources.files), 1)
        cases = (
            ("E_TYPE", 'import {box} from "std:3d"; box=3;svg;'),
            ("E_NAME", 'import {box} from "std:3d"; const box=3;svg;'),
            ("E_IMPORT_DISABLED", 'import {box} from "std:3d"; import {y} from file; svg;'),
        )
        for code, body in cases:
            with self.subTest(body=body), self.assertRaises(VelaError) as caught:
                compile_svg(HEADER + body)
            self.assertEqual(caught.exception.code, code)

    def test_removed_exports_fail_at_the_imported_name(self):
        for name in ("transform", "join", "uv", "bounds", "faceNormal", "raycast"):
            src = HEADER + f'import {{{name} as removed}} from "std:3d"; svg;'
            with self.subTest(name=name), self.assertRaises(VelaError) as caught:
                compile_svg(src)
            self.assertEqual((caught.exception.code, caught.exception.offset), ("E_EXPORT", src.index(name)))

    def test_import_location_and_library_call_site(self):
        entry = HEADER + "import {shape} from part;svg { !space3d {mesh ...shape;} }"
        for field, error in (("nosuch", "E_EXPORT"), ("sphere", "E_TYPE")):
            library = HEADER + f'import {{{field} as make}} from "std:3d";\nexport const shape=make(-1);'
            with self.assertRaises(VelaError) as caught:
                compile_svg(entry, modules={"part.vela": library})
            diagnostic = caught.exception.diagnostic(entry)
            self.assertEqual(diagnostic["code"], error)
            self.assertEqual(diagnostic["file"], "part.vela")
            self.assertEqual(diagnostic["line"], 2 if field == "nosuch" else 3)
            if field == "sphere":
                self.assertEqual(diagnostic["calls"][-1]["name"], "std:3d.sphere")

    def test_incremental_library_rebinds_alias_and_tracks_revision(self):
        entry = HEADER + "import {shape} from part;svg {!space3d {mesh ...shape;}}"
        for backend in BACKENDS:
            with TemporaryDirectory() as directory:
                def run(name, backend=backend):
                    lib = HEADER + f'import {{{name} as make}} from "std:3d";export const shape=make();'
                    options = {"modules": {"part.vela": lib}, "backend": backend}
                    vm = IncrementalCompiler(entry, directory, **options)
                    result = vm.compile()
                    full = Compiler(entry, **options)
                    self.assertEqual(result, full.compile())
                    self.assertEqual(vm.manifest(result)["budget_used"], full.manifest(result)["budget_used"])
                    vm.store.commit()
                    return result, vm.store.stats["module_const_hits"]

                cube, _ = run("box")
                self.assertEqual(run("box"), (cube, 1))
                solid, hits = run("icosahedron")
                self.assertNotEqual(cube, solid)
                self.assertEqual(hits, 0)
                with patch("vela.space3d.extend.api.REVISION", 10001):
                    self.assertEqual(run("icosahedron"), (solid, 0))

    def test_vector_math_and_validation(self):
        prefix = HEADER + 'import {dot,cross,normalize} from "std:3d";'
        body = """const x=[1,0,0], y=[0,1,0], v=[0,3,4];
        svg data-v=$(JSON.stringify([dot(x,y),dot(v,v),cross(x,y),normalize(v),v]));"""
        for backend in BACKENDS:
            output = compile_svg(prefix + body, backend=backend)
            self.assertEqual(json.loads(ET.fromstring(output).get("data-v")),
                             [0, 25, [0, 0, 1], [0, .6, .8], [0, 3, 4]])
        for expr in ("normalize([0,0,0])", "normalize([1,2])", "dot(3,4)", "cross()",
                     "cross([0,0,1],[0,1,Infinity])", "dot([0,0,1],[0,1,true])"):
            with self.subTest(expr=expr), self.assertRaises(VelaError) as caught:
                compile_svg(prefix + f"const x={expr}; svg;")
            self.assertEqual(caught.exception.code, "E_TYPE")


class Core3DTests(unittest.TestCase):
    def test_no_global_box_or_unknown_standard_module(self):
        for body, code in (
            ("svg data-x=$(box());", "E_NAME"),
            ('import {box} from "std:other"; svg;', "E_IMPORT_NOT_FOUND"),
            ('import {box} from "std:3d/../file"; svg;', "E_IMPORT_NOT_FOUND"),
        ):
            with self.subTest(body=body), self.assertRaises(VelaError) as caught:
                compile_svg(HEADER + body)
            self.assertEqual(caught.exception.code, code)

    def test_edges_select_strokes_without_changing_faces(self):
        base = HEADER + """svg "0 0 100 100" { !space3d {
          mesh $([[-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]]) $([[0,1,2],[0,2,3]])
          EDGES fill=red stroke=navy;
        }}"""

        def draw(field):
            root = ET.fromstring(compile_svg(base.replace("EDGES", field), strict_svg=True))
            self.assertFalse(any("edges" in node.attrib for node in root.iter()))
            fill = [p.get("d") for p in root if p.get("fill") == "red"]
            lines = sum(p.get("d").count("L") for p in root if p.get("stroke") == "navy")
            return fill, lines

        fill, count = draw("")
        self.assertTrue(fill)
        self.assertEqual(count, 5)
        self.assertEqual(draw("edges=$([[0,1],[1,0],[1,2],[2,3],[3,0]])"), (fill, 4))
        self.assertEqual(draw("edges=$([])"), (fill, 0))
        for invalid in ("1", "[1]", "[[0,1,2]]", "[[1,3]]", "[[4,1]]", "[[0,0]]"):
            with self.subTest(invalid=invalid), self.assertRaises(VelaError) as caught:
                draw(f"edges=$({invalid})")
            self.assertEqual(caught.exception.code, "E_3D")
