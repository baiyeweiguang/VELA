"""Arc-length, orientation and VM contracts of immutable std:3d curves."""

import json
import math
import unittest
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg
from vela.incremental import IncrementalCompiler
from vela.space3d.core.geometry import cross, dot

from .test_motion import BACKENDS
from .test_native3d import NATIVE

HEADER = '!vela 0.5;import {bezier,catmullRom,sweep} from "std:3d";'
LOOP = "[[0,0,0],[2,0,1],[3,2,0],[0,3,2],[-1,1,-2]]"


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class CurveTests(unittest.TestCase):
    def render(self, body):
        results = []
        for backend in BACKENDS:
            vm = Compiler(HEADER + body, backend=backend, strict_svg=True)
            results.append((vm.compile(), vm.steps, vm.allocated))
        self.assertEqual(results[0], results[-1])
        return ET.fromstring(results[0][0])

    def values(self, setup, expression):
        root = self.render(setup + f"svg data-result=$(JSON.stringify({expression}));")
        return json.loads(root.get("data-result"))

    def test_quadratic_arclength_and_snapshot(self):
        length, mid, tangent, points = self.values("""
            const p=[[0,0,0],[1,1,0],[2,0,0]];
            const c=bezier(p);
            p[1][1]=0;
            const first=c.getPointAt(0);
            first[0]=42;
        """, "[c.getLength(),c.getPointAt(.5),c.getTangentAt(.5),c.getSpacedPoints(2)]")
        self.assertAlmostEqual(length, math.sqrt(2) + math.asinh(1), places=12)
        self.assertLess(math.dist(mid, [1, .5, 0]), 1e-12)
        self.assertLess(math.dist(tangent, [1, 0, 0]), 1e-12)
        self.assertEqual(points, [[0, 0, 0], mid, [2, 0, 0]])

    def test_repeated_handles_and_nonuniform_speed(self):
        for c in ("bezier([[0,0,0],[0,0,0],[0,0,0],[0,0,8]])",
                  "catmullRom([[0,0,0],[0,0,1],[0,0,8]],undefined)"):
            samples, start, end = self.values(
                "const c=" + c + ";",
                "[c.getSpacedPoints(8),c.getTangentAt(0),c.getTangentAt(1)]",
            )
            self.assertEqual(len(samples), 9)
            self.assertEqual(start, [0, 0, 1])
            self.assertEqual(end, start)
            for i, p in enumerate(samples):
                self.assertLess(math.dist(p, [0, 0, i]), 1e-11)

    def test_reversals_inside_arclength_intervals(self):
        for points, expected in (
            ("[[0,0,0],[1,0,0],[-1,0,0]]", 5 / 3),
            ("[[0,0,0],[1,0,0],[-1,0,0],[0,0,0]]", 2 / math.sqrt(3)),
        ):
            length = self.values("const c=bezier(" + points + ");", "c.getLength()")
            self.assertAlmostEqual(length, expected, places=11)

    def test_closed_curve_frame_and_seam(self):
        frames = self.values(
            "const p=" + LOOP + ";p.push(p[0]);const c=catmullRom(p,true);",
            """[0,.001,.37,.5,.999,1].map(u=>{
                const m=c.getFrameAt(u);
                return [c.getPointAt(u),m*[0,0,0],c.getTangentAt(u),
                        m*[1,0,0,0],m*[0,1,0,0],m*[0,0,1,0],m.inverse()*c.getPointAt(u)];
            })""",
        )
        self.assertEqual(frames[0], frames[-1])
        self.assertGreater(dot(frames[1][3], frames[-2][3]), .99)
        for p, origin, tangent, x, y, z, local in frames:
            self.assertEqual(p, origin)
            self.assertEqual(tangent, z[:3])
            self.assertAlmostEqual(dot(x, x), 1)
            self.assertAlmostEqual(dot(y, y), 1)
            self.assertAlmostEqual(dot(z, z), 1)
            self.assertAlmostEqual(dot(x, y), 0)
            self.assertLess(math.dist(cross(x, y), tangent), 1e-12)
            self.assertLess(math.dist(local, [0, 0, 0]), 1e-12)

    def test_sweep_matches_spaced_points(self):
        for curve in ("catmullRom(" + LOOP + ",true)", "bezier([[0,0,0],[1,1,1],[2,1,0]])"):
            equal = self.values(
                "const c=" + curve + ";",
                "JSON.stringify(sweep(.05,c,4))===JSON.stringify(sweep(.05,c.getSpacedPoints(64),4))",
            )
            self.assertTrue(equal)

    def test_frames_are_usable_as_3d_transforms(self):
        root = self.render("""
            const c=bezier([[-2,0,0],[0,1,1],[2,0,0]]);
            svg "0 0 120 120" { !space3d {
                g transform=$(c.getFrameAt(.5)) { line 0 0 0 0 0 1 stroke=navy; }
            }}
        """)
        self.assertTrue(len(root))

    def test_camera_space_animation_samples_frames(self):
        source = HEADER + """
            const c=bezier([[-2,0,0],[0,2,2],[2,0,0]]);
            svg "0 0 200 200" {
                !timeline dur=4s samples=6 { !space3d {
                    g transform=$(t=>c.getFrameAt(t)) { line 0 0 0 0 0 1 stroke=navy; }
                }}
            }
        """
        outputs = []
        for backend in BACKENDS:
            for renderer in ("python", "cpp"):
                vm = Compiler(source, backend=backend, backend3d=renderer)
                outputs.append((vm.compile(), vm.steps, vm.allocated))
        self.assertIn(b"<animate", outputs[0][0])
        self.assertTrue(all(result == outputs[0] for result in outputs))

    def test_invalid_calls_and_budget(self):
        setup = "const c=bezier([[0,0,0],[1,1,1],[2,0,0]]);"
        for expr in (
            "bezier([])", "bezier([[0,0],[1,1],[2,2]])",
            "bezier([[1,1,1],[1,1,1],[1,1,1]])",
            "catmullRom([[0,0,0],[1,1,1]],true)", "catmullRom([[0,0,0],[0,0,0]])",
            "catmullRom([[0,0,0],[1,1,1]],1)", "c.getLength(1)",
            "c.getPointAt(-.1)", "c.getFrameAt(1.1)", "c.getTangentAt(NaN)",
            "c.getSpacedPoints(0)", "c.getSpacedPoints(4097)", "c.getSpacedPoints(2.5)",
        ):
            with self.subTest(expr=expr), self.assertRaises(VelaError) as cm:
                self.render(setup + "const x=" + expr + ";svg;")
            self.assertEqual(cm.exception.code, "E_TYPE")
        for backend in BACKENDS:
            with self.assertRaises(VelaError) as cm:
                compile_svg(HEADER + setup + "const p=c.getSpacedPoints(10);svg;",
                            backend=backend, limits=Limits(array=10))
            self.assertEqual(cm.exception.code, "E_BUDGET")
            self.assertEqual(cm.exception.details["budget"]["used"], 11)

    def test_incremental_capture(self):
        for backend in BACKENDS:
            with TemporaryDirectory() as directory:
                for height in (1, 4, 4):
                    source = HEADER + f"const c=bezier([[0,0,0],[2,{height},0],[4,0,0]]);" + """
                        function center(){return c.getPointAt(.5);}
                        svg { const p=center();circle $(p[0]) $(p[1]) 1; }
                    """
                    vm = IncrementalCompiler(source, directory, backend=backend)
                    result = vm.compile()
                    self.assertEqual(result, compile_svg(source, backend=backend))
                    self.assertAlmostEqual(float(ET.fromstring(result)[0].get("cy")), height / 2)
                    vm.store.commit()
