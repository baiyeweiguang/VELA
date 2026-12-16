"""Check native angle reduction and rounding against the integer reference."""

import importlib
import importlib.util
import math
import random
import struct
import sys
import unittest
from unittest.mock import patch

from vela.common.rotation import sincos


@unittest.skipUnless(importlib.util.find_spec("_vela_nativevm"), "optional computation VM")
class NativeSincosTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.native = importlib.import_module("_vela_nativevm")
        if not hasattr(cls.native, "sincos"):
            raise unittest.SkipTest("older computation VM")

    def check(self, x):
        self.assertEqual(struct.pack("dd", *self.native.sincos(x)),
                         struct.pack("dd", *sincos(x)), x.hex())

    @patch("vela.rotation.sincos", side_effect=AssertionError("unexpected fallback"))
    def test_boundaries(self, _fallback):
        # Both sides of the small-angle, series, quadrant and table cutoffs.
        angles = [0.0, 5e-324, 2.0**-27, 0.125, math.nextafter(2.0**24, 0.0)]
        angles.extend(k * math.pi / 4 for k in range(1, 10))
        angles.extend(k / 256 for k in range(32, 203))
        for a in angles:
            for x in (math.nextafter(a, 0.0), a, math.nextafter(a, math.inf)):
                if x < 2**24:
                    self.check(x)
                    self.check(-x)

    @patch("vela.rotation.sincos", side_effect=AssertionError("unexpected fallback"))
    def test_random_magnitudes(self, _fallback):
        rng = random.Random(431)
        for _ in range(1024):
            self.check(math.ldexp(rng.uniform(-1, 1), rng.randrange(-27, 25)))

    def test_wide_reduction_and_nonfinite(self):
        for x in (2.0**24, 1e100, sys.float_info.max, math.inf, math.nan):
            for angle in (x, -x):
                self.check(angle)
