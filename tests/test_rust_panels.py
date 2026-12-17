"""Panel input normalization, clipped tiles and adaptive subdivision."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, VelaError, compile_svg

from .test_space import PINHOLE, space
from .test_uvmesh import ART, FOLDED


class PanelTests(unittest.TestCase):
    def test_uv_formats_and_lazy_fan(self):
        def scene(uv):
            return space('mesh "-2 1 0 2 1 0 2 -1 0 -2 -1 0" $([[0,1,2,3]]) '
                         'viewBox="-5 2 31 24" uv=' + uv + ART)

        first = compile_svg(scene("$([[0,0],[1,0],[1,1],[0,1]])"))
        self.assertEqual(len(ET.fromstring(first).findall(".//{*}use[@transform]")), 2)
        for uv in ("$([0,0,1,0,1,1,0,1])", '"0 0,1 0,1 1,0 1"'):
            self.assertEqual(compile_svg(scene(uv)), first)
        for uv in ("$([[0,0],[1,0],[1,1]])", "$([[0,0],[1,0],[1,1],[0,-1]])",
                   "$([[0,0],[1,0],[1,1],[true,1]])", '"0 0 1 0 1 1 1 1"'):
            with self.subTest(uv=uv), self.assertRaises(VelaError) as err:
                compile_svg(scene(uv))
            self.assertEqual(err.exception.code, "E_3D")

    def test_clipping_and_adaptive_subdivision(self):
        transforms = ('', 'transform="translate(.2 0 0) rotateY(-53.130102354)"')
        counts = []
        for ortho, transform in (("", transforms[0]), ("", transforms[1]), ("ortho", transforms[1])):
            source = space(
                'plane -2 -1 0 4 2 tolerance=.25 ' + transform + ART,
                view=f"!camera 0 0 3 near=2 far=10;!intrinsic {ortho} 72 75 50 50;",
            )
            svg = ET.fromstring(compile_svg(source))
            tiles = svg.findall(".//{*}use[@transform]")
            self.assertTrue(tiles)
            self.assertTrue(all(t.get("transform").startswith("matrix(") for t in tiles))
            counts.append(len(tiles))
        self.assertGreater(counts[1], counts[0])
        self.assertGreater(counts[1], counts[2])

    def test_folded_mesh_keeps_its_source_and_visible_outline(self):
        source = space(FOLDED, view=PINHOLE)
        expected = compile_svg(source)
        for jobs in (1, 4):
            vm = Compiler(source, jobs=jobs)
            self.assertEqual(vm.compile(), expected)
            self.assertEqual(vm.node_count, sum(1 for _ in ET.fromstring(expected).iter()))
        root = ET.fromstring(expected)
        self.assertEqual(len(root.findall(".//*[@id='paint']")), 1)
        self.assertEqual(len(root.findall(".//*[@id='outline']/{*}path")), 4)
