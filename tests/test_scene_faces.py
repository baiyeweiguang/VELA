"""Face winding, animated lighting and UV paint identity through the scene compiler."""

import unittest
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg

from .test_dynamic3d import frames
from .test_space import VIEW, space

QUAD = 'mesh3! "0 0 0 1 0 0 1 1 0 0 1 0" $([[0,1,2,3]]) '
LIGHT = "light=$([0,0,1]) ambient=.5"
MOTION = "light=$(time===.5?[1,0,0]:[0,0,1]) ambient=$(time===1?0:.5)"


class FaceTests(unittest.TestCase):
    def test_static_and_animated_shading(self):
        for shape in (QUAD, "ellipse3! 0 0 0 1 2 "):
            for fill, color, shade in (
                ("#0103FF", "#0103ff", "#000280"),
                ("#Bdf", "#bbddff", "#5e6e80"),
            ):
                body = shape + f"fill={fill};"
                with self.subTest(shape=shape, fill=fill):
                    root = ET.fromstring(compile_svg(space(body, VIEW + LIGHT)))
                    self.assertEqual(root[0].get("fill"), color)
                    roots = frames(space(body, VIEW + MOTION), 0, .5, 1)
                    self.assertEqual([r[0].get("fill") for r in roots], [color, shade, color])
            path = space(shape + "fill=none;", VIEW + MOTION)
            for root in frames(path, 0, .5, 1):
                self.assertTrue(all(node.get("fill") == "none" for node in root))
            for fill, message in (("transparent", "opaque"), ("navy", "#rgb")):
                with self.assertRaisesRegex(VelaError, message):
                    compile_svg(space(shape + f"fill={fill};", VIEW + LIGHT))

    def test_degenerate_faces_precede_bad_paint(self):
        for points, message in (
            ("0 0 0 0 0 0 1 0 0 0 1 0", "coincide"),
            ("0 0 0 1 0 0 0 0 1 0 1 0", "coplanar"),
            ("0 0 0 1 0 0 .2 .2 0 0 1 0", "convex"),
        ):
            source = space('mesh3! "' + points + '" $([[0,1,2,3]]) fill=transparent;', VIEW + LIGHT)
            with self.assertRaisesRegex(VelaError, message) as caught:
                compile_svg(source)
            self.assertEqual(caught.exception.code, "E_3D")

    def test_uv_tracks_and_lazy_budget(self):
        body = QUAD + 'uv="0 0 1 0 1 1 0 1" clipId=visible texture=$(fragment {rect! 0 0 1 1;});'
        static = ET.fromstring(compile_svg(space(body, VIEW + LIGHT)))
        for svg in [static, *frames(space(body, VIEW + MOTION), 0, .5, 1)]:
            self.assertEqual(len(svg.find(".//*[@id='visible']")), 2)
            self.assertEqual(len(svg.findall(".//{*}use[@transform]")), 2)
        bad = space(body.replace("1 1 0 1", "1 1 1 1"))
        with self.assertRaises(VelaError) as caught:
            compile_svg(bad)
        self.assertEqual(caught.exception.code, "E_3D")
        with self.assertRaises(VelaError) as caught:
            compile_svg(bad, limits=Limits(steps=5))
        self.assertEqual(caught.exception.code, "E_BUDGET")
