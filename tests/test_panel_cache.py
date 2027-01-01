"""Projection replay uses the current artwork, including its source locations."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, Limits, VelaError
from vela.incremental import IncrementalCompiler

from .test_space import document, space
from .test_uvmesh import FOLDED


class PanelCacheTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def build(self, source, **options):
        full = Compiler(source, **options)
        vm = IncrementalCompiler(source, self.root, **options)
        expected, actual = full.compile(), vm.compile()
        self.assertEqual(actual, expected)
        self.assertEqual(vm.byte_count, full.byte_count)
        a, b = full.manifest(expected), vm.manifest(actual)
        for key in ("budget_used", "origins", "inspection", "pending", "duplicates", "svg_optimization"):
            self.assertEqual(a[key], b[key], key)
        self.assertEqual(a["backend3d"], b["backend3d"])
        vm.store.commit()
        return vm.store.stats

    def test_transformed_planes_keep_current_groups_and_backings(self):
        original = document("""
            let calls=0;
            macro sign(x,color) {
              plane3! $x -1 0 3 2 viewBox="0 0 30 20" transform="rotateY(35)" texture=$(fragment {
                calls++;
                g! {rect! 0 0 30 20 fill=$color opacity=.7;}
                text! 5 10 { characters! $color; }
              });
            }
            stage! fx=100 fy=100 { sign(-3,"gold"); sign(0,"green"); }
            text! { characters! $calls; }
        """)
        edited = original.replace('"gold"', '"#ffd27a"').replace("calls++;", "calls+=2; g! {circle! 1 1 1;}")
        opts = dict(optimization=1, strict_svg=True)
        self.build(original, **opts)
        stats = self.build("// moved\n" + edited, **opts)
        self.assertEqual(stats["projection_hits"], 1)
        self.assertEqual(stats["projection_stores"], 0)

    def test_uv_content_edits_and_geometry_invalidation(self):
        edited = space(FOLDED.replace("fill=red", "fill=black"))
        opts = dict(optimization=2, optimize_2d=True)
        self.build(space(FOLDED), **opts)
        self.assertEqual(self.build(edited, **opts)["projection_hits"], 1)
        moved = edited.replace("10 20 200 80", "10 20 210 80")
        self.assertEqual(self.build(moved, **opts)["projection_hits"], 0)

    def test_empty_panels_and_identifier_sequence(self):
        src = document("""
            stage! {plane3! -2 -1 0 4 2 texture=$(fragment {});}
            stage! {plane3! -1 -1 0 2 2 texture=$(fragment {circle! 1 1 1;});}
        """)
        self.build(src)
        self.assertEqual(self.build(src.replace("{}", "{rect! 0 0 1 1;}"))["projection_hits"], 0)

    def test_artwork_is_charged_and_validated_again(self):
        src = space("plane3! -2 -1 0 4 2 texture=$(fragment {circle! 1 1 1 id=dot; use! #dot;});")
        vm = Compiler(src)
        vm.compile()
        opts = dict(strict_refs=True, limits=Limits(nodes=vm.node_count))
        self.build(src, **opts)
        for edited, code in (
            (src.replace("use! #dot", "use! #missing"), "E_REFERENCE"),
            (src.replace("use! #dot", "rect! 0 0 1 1; use! #dot"), "E_BUDGET"),
        ):
            with self.subTest(code=code):
                with self.assertRaises(VelaError) as expected:
                    Compiler(edited, **opts).compile()
                with self.assertRaises(VelaError) as actual:
                    IncrementalCompiler(edited, self.root, **opts).compile()
                self.assertEqual(actual.exception.code, code)
                self.assertEqual(actual.exception.offset, expected.exception.offset)
