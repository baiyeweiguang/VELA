"""Regression vectors for platform-sensitive inputs to 3D visibility."""

import math
import sys
import unittest

from vela.common.rotation import rotation, sincos
from vela.vm.values import math_call


class RotationTests(unittest.TestCase):
    def test_shared_edge_coefficients(self):
        # A one-ulp change in these coefficients can reorder closed subpaths.
        for degrees, sine, cosine in (
            (351, "-0x1.4060b67a8537ep-3", "0x1.f9b24942fe45bp-1"),
            (242.5, "-0x1.c62648af6576fp-1", "-0x1.d8d4a0e345740p-2"),
            (7.5, "0x1.0b5150f6da2d0p-3", "0x1.fb9ea92ec689bp-1"),
        ):
            with self.subTest(degrees=degrees):
                pair = (float.fromhex(sine), float.fromhex(cosine))
                self.assertEqual(rotation(degrees), pair)
                self.assertEqual(rotation(degrees - 360), pair)
                radians = math.radians(degrees)
                self.assertEqual(math_call("sin", [radians]), pair[0])
                self.assertEqual(math_call("cos", [radians]), pair[1])

    def test_range_reduction(self):
        # Radians retain the binary64 residual of pi, unlike a full orbit.
        self.assertEqual(rotation(360), (0.0, 1.0))
        for x, sine, cosine in (
            (math.pi, "0x1.1a62633145c07p-53", "-0x1p+0"),
            (math.tau, "-0x1.1a62633145c07p-52", "0x1p+0"),
            (2.0**24, "-0x1.8f22f8433d6eep-1", "0x1.40ad67f3f0c9ap-1"),
            (sys.float_info.max, "0x1.452fc98b34e97p-8", "-0x1.fffe62ecfab75p-1"),
        ):
            s, c = float.fromhex(sine), float.fromhex(cosine)
            self.assertEqual(sincos(x), (s, c))
            self.assertEqual(sincos(-x), (-s, c))

    def test_special_values(self):
        for x in (0.0, -0.0, 5e-324, -5e-324, 0.0):
            s, c = sincos(x)
            self.assertEqual((s.hex(), c), (x.hex(), 1.0))
        for x in (math.inf, -math.inf, math.nan):
            self.assertTrue(all(math.isnan(v) for v in sincos(x)))
