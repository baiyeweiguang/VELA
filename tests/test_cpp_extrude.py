"""Exercise exact orientation, bridge selection and SVG sampling in native extrusion."""

import json
import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError

from .test_native3d import NATIVE
from .test_std3d_extrude import HEADER


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class NativeExtrudeTests(unittest.TestCase):
    def build(self, profile, **options):
        source = HEADER + f"const m=extrude({profile},1);svg data-m=$(JSON.stringify(m));"
        vm = Compiler(source, backend="python", seed=17, **options)
        return json.loads(ET.fromstring(vm.compile()).get("data-m"))

    def test_exact_orientation(self):
        for profile, bottom in (
            # The two rounded products agree, but the exact determinant is 1.
            ("[[0,0],[134217728,134217727],[134217729,134217728]]", [2, 1, 0]),
            ("[[0,0],[0,5e-324],[5e-324,0]]", [0, 1, 2]),
            ("[[1e24,0],[0,5e-324],[-1e24,0],[0,-5e-324]]", [3, 2, 1, 0]),
        ):
            with self.subTest(profile=profile):
                mesh = self.build(profile)
                n = len(bottom)
                self.assertEqual(mesh["faces"][0], bottom)
                self.assertEqual(mesh["faces"][1], [i + n for i in reversed(bottom)])
                self.assertEqual(len(mesh["edges"]), 3 * n)

    def test_bridge_order_and_path_sampling(self):
        # Distances to both right corners round to the same binary64.
        near = self.build("[[[0,0],[1e6,0],[1e6,8],[0,8]],[[2,2],[4,4.000000000000001],[2,6]]]")
        self.assertEqual(near["faces"][:6:2], [[2, 1, 0], [4, 5, 2], [4, 2, 0]])
        # Ties retain shell order. Holes are processed right to left.
        holes = self.build('"M0 0H16V8H0Z M2 2H4V4H2Z M8 2H11V4H8Z M9 2.5H10V3H9Z"')
        self.assertEqual(holes["faces"][:6:2], [[9, 1, 2], [10, 9, 2], [10, 2, 3]])
        self.assertEqual(len(holes["faces"]), 46)
        curve = self.build('new Path2D("M-2 0 C-2 1 -1 2 0 2 A2 2 0 0 0 2 0 L0 -2Z")')
        self.assertEqual(curve["faces"][0], list(reversed(range(34))))
        self.assertEqual(curve["vertices"][1], [-1.988525390625, -0.187255859375, 0])

    def test_diagnostics_and_budget_accounting(self):
        for profile, message in (
            ("[[0,0],[1,1],[0,1],[1,0]]", "self-intersecting"),
            ("[[0,0],[2,0],[1,0],[2,1]]", "backtracking"),
            ('"M0 0H4V4H0Z M1 0H2V1H1Z"', "touching"),
            ('"M0 0L2 1L2 2"', "closed with Z"),
        ):
            with self.subTest(profile=profile), self.assertRaises(VelaError) as caught:
                self.build(profile)
            self.assertEqual(caught.exception.code, "E_TYPE")
            self.assertEqual(caught.exception.offset, len(HEADER + "const m=extrude"))
            self.assertIn(message, str(caught.exception))
        for metric, limit, used in (("steps", 100, 148), ("allocation", 4000, 7988), ("array", 11, 12)):
            with self.subTest(metric=metric), self.assertRaises(VelaError) as caught:
                self.build('"M0 0H3V2H0Z"', limits=Limits(**{metric: limit}))
            self.assertEqual(caught.exception.code, "E_BUDGET")
            budget = caught.exception.details["budget"]
            self.assertEqual((budget["metric"], budget["used"], budget["limit"]),
                             (metric, used, limit))
