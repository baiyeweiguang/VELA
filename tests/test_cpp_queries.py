"""Check live camera parity and independent std:3d projection contracts."""

import json
import math
import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError

from .test_native3d import NATIVE

HEADER = '!vela 0.5;import {project,bounds,dot,cross,normalize} from "std:3d";'


class CameraTests(unittest.TestCase):
    def test_multiple_camera_rotations_on_nonuniform_frames(self):
        source = """!vela 0.5;
          svg "0 0 200 100" {
            const seen=[];
            function record(t){
              seen.push(camera.project(["1.5",-1,0],-33+t));
              return "scale(1)";
            }
            !space3d {
              !orbit 270 keyTimes="0;.123;1";
              !camera eye=$(t=>[2+t,3,10]) up=$([1,3,-1]);
              !intrinsic fx=$(t=>90+50*t) fy=70;
              point 0 0 0 transform=$record;
            }
            g data-poses=$(JSON.stringify(seen));
          }
        """

        def run(renderer):
            vm = Compiler(source, backend="python", backend3d=renderer)
            return vm.compile(), vm.steps, vm.allocated

        expected = run("python")
        if NATIVE:
            self.assertEqual(run("cpp"), expected)
        poses = json.loads(ET.fromstring(expected[0])[-1].get("data-poses"))
        self.assertEqual(len(poses), 3)
        for point, x in zip(poses, (111.4267753983, 115.7855381909, 91.2021433748)):
            self.assertAlmostEqual(point[0], x)
            self.assertTrue(point[5])

    def test_reject_unit_in_camera_rotation(self):
        for renderer in (("python", "cpp") if NATIVE else ("python",)):
            source = '!vela 0.5; svg {const p=camera.project("0 1 2","1rad");}'
            with self.assertRaises(VelaError) as caught:
                Compiler(source, backend3d=renderer).compile()
            self.assertEqual(caught.exception.code, "E_3D")
            self.assertEqual(caught.exception.offset, source.index("("))


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class QueryTests(unittest.TestCase):
    def test_live_and_independent_defaults(self):
        for canvas, cx, cy, height, visible in (
            ('width="310.25px"', 155.125, 75, 150, True),
            ('height=100', 150, 50, 100, True),
            ('"10 15 220 125"', 120, 77.5, 125, False),
        ):
            with self.subTest(canvas=canvas):
                src = HEADER + "svg " + canvas + """ {
                  const p=[40,8,0];
                  g data-q=$(JSON.stringify([
                    camera.project(p), project({},p), project({mode:"ortho"},p),
                    project({viewBox:"10 0 300 150",eye:[3,4,10]},p),
                    camera.project("1,2,3","-720.123")
                  ]));
                }"""
                # The core camera here uses the independent Python projection.
                out = Compiler(src, backend3d="python").compile()
                self.assertEqual(out, Compiler(src, backend3d="cpp").compile())
                queries = json.loads(ET.fromstring(out)[0].get("data-q"))
                live, projected, ortho, behind, rotated = queries
                self.assertAlmostEqual(rotated[3], 7.00215366616)
                self.assertEqual(live, projected)
                self.assertIsNone(behind)
                scale = height * math.sqrt(3) / 20
                for point in (projected, ortho):
                    self.assertAlmostEqual(point[0], cx + 40 * scale)
                    self.assertAlmostEqual(point[1], cy - 8 * scale)
                    self.assertEqual(point[5], visible)

    def test_subnormal_direction_and_bounds(self):
        source = HEADER + """
          const x=normalize([5e-324,1e-323,5e-324]), y=[1,2,3];
          const b=bounds({vertices:[x,y,cross(x,y)]});
          svg data-v=$(JSON.stringify([dot(x,y),x,b]));
        """
        result = ET.fromstring(Compiler(source).compile())
        product, unit, bounds = json.loads(result.get("data-v"))
        s = 1 / math.sqrt(6)
        self.assertAlmostEqual(product, 8 * s)
        self.assertEqual(unit, [s, 2 * s, s])
        for actual, expected in ((bounds["min"], [s, -2 * s, 0]), (bounds["max"], [4 * s, 2, 3])):
            for a, b in zip(actual, expected):
                self.assertAlmostEqual(a, b)

    def test_error_precedence_and_budget(self):
        for expr, code, message in [
            ('project({mode:"bad",eye:[0,0,0]},[1,2,3])', "E_3D", "Degenerate direction vector"),
            ('project({up:[0,0,0],near:-1},[1,2,3])', "E_3D", "Degenerate direction vector"),
            ('project({viewBox:"bad",fx:false},[0,0,0])', "E_TYPE", "3D parameters must be finite"),
            ('project({viewBox:[0,1,2]},[0,0,0])', "E_TYPE", "4 coordinate components"),
            ('dot([1],[0,0,true])', "E_TYPE", "3 coordinate components"),
        ]:
            source = HEADER + "svg { const p=" + expr + "; }"
            with self.subTest(expr=expr), self.assertRaises(VelaError) as caught:
                Compiler(source).compile()
            self.assertEqual(caught.exception.code, code)
            self.assertEqual(caught.exception.offset, source.index("("))
            self.assertIn(message, str(caught.exception))
        with self.assertRaises(VelaError) as caught:
            Compiler(HEADER + "svg {const p=project({},[0,0,0]);}", limits=Limits(array=5)).compile()
        self.assertEqual(caught.exception.code, "E_BUDGET")
        budget = caught.exception.details["budget"]
        self.assertEqual((budget["metric"], budget["used"]), ("array", 6))
