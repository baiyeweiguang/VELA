"""Checks for the private whole-scene binding that do not use the VELA parser."""

import importlib
import importlib.util
import math
import unittest
from dataclasses import asdict

from vela import Limits
from vela.paths import fmt


@unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "optional native extension")
class BindingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.native = importlib.import_module("_vela_native3d")

    def setUp(self):
        self.state = {"steps": 10, "allocated": 10, "limits": asdict(Limits())}
        self.options = {"projection_digits": 6}
        self.line = ["line", [(0, 0, 0), (1, 0, 0)], [], [(0, 1)], None, True, False, False]
        self.scene = {
            "camera": ((0, 0, 4), (0, 0, 0), (0, 1, 0), 0.01, 1e9),
            "lens": (10, 10, 50, 50, False),
            "viewport": None, "paints": 0, "shapes": [self.line],
            "orbit": (360, [(1, 0), (0, -1), (-1, 0), (0, 1)]),
        }

    def render(self, cancel=None):
        return self.native.render_scene(self.scene, self.options, self.state, cancel)

    def test_binary64_format_and_rounding(self):
        for digits in range(11):
            half = 0.5 / 10**digits
            for magnitude in (
                0.0, 0.5, 1.5, 2.5, 1.125, 2.675, 0.0000005, 10**18 + 0.0,
                half, math.nextafter(half, math.inf), math.nextafter(half, 0.0),
            ):
                for x in (magnitude, -magnitude):
                    with self.subTest(x=x, digits=digits):
                        text, rounded = self.native._format(x, digits)
                        self.assertEqual(text, fmt(x, digits))
                        self.assertEqual(rounded, round(x, digits))

    def test_frame_reuse_and_owned_inputs(self):
        expected = self.render()
        self.assertEqual(expected["frame_refs"], [0, 1, 2, 3, 0])
        self.assertEqual(len(expected["frames"]), 4)
        self.assertTrue(expected["frames"][0][1])

        def clear_original():
            self.line[1].clear()
            self.scene["orbit"][1].clear()
            self.scene.clear()
            return False

        result = self.render(clear_original)
        self.assertFalse(self.scene)
        for field in ("frames", "frame_refs", "counters"):
            self.assertEqual(result[field], expected[field])

    def test_malformed_buffers_and_alias_expansion(self):
        for index, value in (
            (0, "unknown"), (1, []), (1, [(0, 0, 0), (0, math.nan, 1)]),
            (1, [(0, 1), (0, 0, 1)]), (2, [((0, 1, 0), 0)]),
            (3, [(0, 2)]), (3, [(0, -1)]), (3, [(0, 1 << 80)]), (3, [(0,)]),
            (4, ((0, 0, 0),) * 3), (6, 1),
        ):
            with self.subTest(index=index, value=value):
                shape = self.line.copy()
                shape[index] = value
                self.scene["shapes"] = [shape]
                with self.assertRaises((ValueError, OverflowError)):
                    self.render()
        self.state["limits"]["allocation"] = 1
        self.scene["shapes"] = [self.line] * 20000
        with self.assertRaisesRegex(ValueError, "allocation limit"):
            self.render()

    def test_dynamic_payload_indices_lengths_and_copy(self):
        identity = ((1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, 0))
        poses = [identity] * 5
        for motion in [
            (None, None, [], [0]), (None, None, [poses], [-1]),
            (None, None, [poses], [1]), (None, None, [poses], []),
            (None, None, [poses[:4]], [0]), (None, None, [[identity[:3]] * 5], [0]),
            ([self.scene["camera"]] * 4, None, [], [None]),
            (None, [self.scene["lens"]] * 4, [], [None]),
        ]:
            with self.subTest(motion=motion), self.assertRaises((ValueError, OverflowError)):
                self.scene["motion"] = motion
                self.render()
        self.scene["motion"] = (None, None, [poses], [0])
        expected = self.render()
        self.assertEqual(expected["frame_refs"], list(range(5)))
        def clear_original():
            poses.clear()
            self.scene.clear()
            return False
        self.assertEqual(self.render(clear_original)["frames"], expected["frames"])

    def test_invalid_scene_options(self):
        for key, value in (
            ("camera", ()), ("lens", (1, 1, math.inf, 0, False)),
            ("viewport", (0, 0, 0, 1)), ("orbit", (360, 4)),
            ("orbit", (360, [(0, 1)])), ("orbit", (360, [(0, 1)] * 2049)),
            ("orbit", (360, [(math.nan, 0), (0, 1)])),
            ("orbit", (360, [(0, 2), (0, 1)])),
            ("orbit", (360, [(0,), (0, 1)])),
        ):
            old = self.scene[key]
            self.scene[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.render()
            self.scene[key] = old
        self.options["projection_digits"] = 7
        with self.assertRaises(ValueError):
            self.render()
