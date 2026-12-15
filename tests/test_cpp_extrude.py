"""Exercise the exact predicates and the shared SVG sampler in native extrusion."""

import importlib.util
import unittest
from unittest.mock import patch

from vela import Compiler, Limits, VelaError

from .test_std3d_extrude import HEADER


@unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "optional native extension")
class NativeExtrudeTests(unittest.TestCase):
    def compare(self, profile, **options):
        source = HEADER + f"const m=extrude({profile},1);svg data-m=$(JSON.stringify(m));"

        def run(backend):
            vm = Compiler(source, backend3d=backend, seed=17, **options)
            try:
                result = vm.compile()
            except VelaError as exc:
                result = (exc.code, exc.offset, str(exc), exc.details)
            return result, vm.steps, vm.allocated

        expected = run("python")
        with patch("vela.std3d_extrude._contours", side_effect=AssertionError("Python mesh")):
            self.assertEqual(run("cpp"), expected)
        return expected[0]

    def test_exact_orientation_and_bridge_order(self):
        for profile in (
            # The two rounded products agree, but the exact determinant is 1.
            "[[0,0],[134217728,134217727],[134217729,134217728]]",
            "[[0,0],[0,5e-324],[5e-324,0]]",
            "[[1e24,0],[0,5e-324],[-1e24,0],[0,-5e-324]]",
            # Distances to both right corners round to the same binary64.
            "[[[0,0],[1e6,0],[1e6,8],[0,8]],[[2,2],[4,4.000000000000001],[2,6]]]",
            # Ties retain shell order. Holes are processed right to left.
            '"M0 0H16V8H0Z M2 2H4V4H2Z M8 2H11V4H8Z M9 2.5H10V3H9Z"',
            'new Path2D("M-2 0 C-2 1 -1 2 0 2 A2 2 0 0 0 2 0 L0 -2Z")',
        ):
            with self.subTest(profile=profile):
                self.assertIsInstance(self.compare(profile), bytes)

    def test_diagnostics_and_budget_accounting(self):
        for profile in (
            "[[0,0],[1,1],[0,1],[1,0]]",
            "[[0,0],[2,0],[1,0],[2,1]]",
            '"M0 0H4V4H0Z M1 0H2V1H1Z"',
            '"M0 0L2 1L2 2"',
        ):
            with self.subTest(profile=profile):
                self.assertEqual(self.compare(profile)[0], "E_TYPE")
        for limits in (Limits(steps=100), Limits(allocation=4000), Limits(array=11)):
            with self.subTest(limits=limits):
                self.assertIsInstance(self.compare('"M0 0H3V2H0Z"', limits=limits), tuple)
