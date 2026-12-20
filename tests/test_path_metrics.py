"""Arc lengths and point queries through the VELA 0.3 public compiler API."""

import json
import math
import unittest
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg, format_source


def document(body):
    return '!vela 0.3;svg "0 0 100 100" {' + body + "}"


def xml(source, **options):
    return ET.fromstring(compile_svg(source, strict_refs=True, **options))


def measure(d, distances="0,L/2,L"):
    source = document(f"""
        const p=new Path2D({json.dumps(d)});
        const L=p.getTotalLength();
        const points=[{distances}].map(s=>p.getPointAtLength(s));
        g result=$(JSON.stringify([L,points]));
    """)
    length, points = json.loads(xml(source, strict_svg=True)[0].get("result"))
    return length, [(p["x"], p["y"]) for p in points]


class PathMetricTests(unittest.TestCase):
    def assertPoint(self, point, x, y):
        self.assertAlmostEqual(point[0], x, places=8)
        self.assertAlmostEqual(point[1], y, places=8)

    def test_lines_implicit_commands_and_close(self):
        self.assertEqual(
            measure("m.5-.5 3e0,4h-3v-4z", "0,5,8,L"),
            (12, [(0.5, -0.5), (3.5, 3.5), (0.5, 3.5), (0.5, -0.5)]),
        )
        self.assertEqual(measure("M4 5l3 4zZl0 5", "5,10,L"), (15, [(7, 9), (4, 5), (4, 10)]))

    def test_subpaths_clamping_and_zero_length(self):
        length, points = measure("M2 3M7 8H17M30 10l3 4M200 240", "-1,0,5,10,12,15,99")
        self.assertEqual(length, 15)
        self.assertEqual(points[:4], [(2, 3), (2, 3), (12, 8), (17, 8)])
        self.assertPoint(points[4], 31.2, 11.6)
        self.assertEqual(points[5:], [(33, 14)] * 2)
        self.assertEqual(measure("M2 3h0M4 5Z", "0,1"), (0, [(2, 3)] * 2))
        self.assertEqual(measure("", ""), (0, []))

    def test_bezier_arc_length_and_inversion(self):
        length, points = measure("M0 0 Q50 100 100 0")
        self.assertAlmostEqual(length, 50 * math.sqrt(5) + 25 * math.asinh(2), places=8)
        self.assertPoint(points[1], 50, 50)
        length, points = measure("M0 0 C0 100 100 100 100 0", "0,50,L/2,L")
        self.assertAlmostEqual(length, 200)
        self.assertPoint(points[1], 10.5892543025, 48.3523951794)
        self.assertPoint(points[2], 50, 75)
        self.assertEqual(points[-1], (100, 0))
        # The parameter varies as the cube root of distance along this line.
        _, points = measure("M0 0C0 0 0 0 80 0", "1,21,77")
        for p, x in zip(points, (1, 21, 77)):
            self.assertPoint(p, x, 0)

    def test_cusps_and_double_reversal(self):
        length, points = measure("M0 0C100 0-100 0 0 0", "L/4,3*L/4")
        self.assertAlmostEqual(length, 200 / math.sqrt(3))
        self.assertPoint(points[0], length / 4, 0)
        self.assertPoint(points[1], -length / 4, 0)
        # dx/dt = 3000(t - .27)(t - .40). Both turns lie in a short interval.
        self.assertAlmostEqual(measure("M0 0 C108 0 -119 0 319 0")[0], 321.197)
        # A split arbitrarily close to zero must still refine the larger piece.
        self.assertAlmostEqual(
            measure("M0 0 C0 10 10 20.000000000001 30 .000000000003")[0],
            measure("M0 0 C0 10 10 20 30 0")[0],
        )

    def test_smooth_controls_reflect_and_reset(self):
        for short, long in [
            (
                "M1 2 q3 4 6 0 t6 0 6 0 h1 t6 0",
                "M1 2 Q4 6 7 2 Q10 -2 13 2 Q16 6 19 2 H20 Q20 2 26 2",
            ),
            (
                "M0 0 c2 2 4 2 6 0 s4 -2 6 0 4 2 6 0 v4 s4 2 6 0",
                "M0 0 C2 2 4 2 6 0 C8 -2 10 -2 12 0 C14 2 16 2 18 0 V4 C18 4 22 6 24 4",
            ),
        ]:
            with self.subTest(short=short):
                samples = "L/8,L/3,2*L/3,.9*L,L"
                self.assertEqual(measure(short, samples), measure(long, samples))

    def test_ellipses_sweeps_and_packed_flags(self):
        for d, length, x, y in [
            ("M10 0 A10 10 0 010 10", 5 * math.pi, math.sqrt(50), math.sqrt(50)),
            ("M10 0 A-10 -10 0 1 0 0 10", 15 * math.pi, -math.sqrt(50), -math.sqrt(50)),
            ("M0 0 a2 2 0 01 10 0", 5 * math.pi, 5, -5),  # corrected radii
            ("M0 8 A8 4 90 0 1 0 -8", 19.37689644109535, -4, 0),
            ("M0 1 A1 1e-18 90 0 1 0 -1", 2, -1e-18, 0),
            ("M0 0 A0 4 0 0 0 3 4 A1 2 0 1 1 3 4", 5, 1.5, 2),
        ]:
            with self.subTest(d=d):
                actual, pts = measure(d)
                self.assertAlmostEqual(actual, length, places=8)
                self.assertPoint(pts[1], x, y)

    def test_snapshots_and_timeline(self):
        source = document("""
            const d="M0 0L3 4h5";
            const p=new Path2D(d);
            const q=p.getPointAtLength(5);
            q.x=100;
            path $d;
            !timeline dur=1s samples=2 {
                circle 0 0 1 {
                    animate cx values=$(t=>p.getPointAtLength(t*p.getTotalLength()).x);
                }
            }
        """)
        root = xml(source, strict_svg=True)
        self.assertEqual(root[1][0].get("values"), "0;3;8")
        self.assertEqual(compile_svg(format_source(source, True)), compile_svg(source))

    def test_diagnostics(self):
        for d in ["L0 0", "M0 0L1,", "M1 2A3 4 0 21 5 6", "M0 0l1e999 0", "M1e308 1h1e308"]:
            with self.subTest(d=d), self.assertRaises(VelaError) as caught:
                measure(d)
            self.assertEqual(caught.exception.code, "E_SVG_PATH")
        for expr in [
            "new Path2D(12)",
            "new Path2D('').getPointAtLength(0)",
            "new Path2D('M0 0').getPointAtLength(NaN)",
            "new Path2D('M0 0').getPointAtLength(Infinity)",
            "new Path2D('M0 0').getPointAtLength()",
        ]:
            with self.subTest(expr=expr), self.assertRaises(VelaError) as caught:
                compile_svg(document(f"const p={expr};"))
            self.assertEqual(caught.exception.code, "E_TYPE")

    def test_index_budgets_and_reuse(self):
        source = document("""
            const p=new Path2D("M0 0"+"h1".repeat(512));
            for(let i=0;i<200;i++){p.getPointAtLength(i);}
        """)
        compile_svg(source, limits=Limits(steps=30000))
        for metric, limit in [("steps", 500), ("allocation", 12000), ("array", 128)]:
            with self.subTest(metric=metric), self.assertRaises(VelaError) as caught:
                compile_svg(source, limits=Limits(**{metric: limit}))
            self.assertEqual(caught.exception.code, "E_BUDGET")
            self.assertEqual(caught.exception.details["budget"]["metric"], metric)

    def test_edit_path_records_and_map_absolute_handles(self):
        src = document("""
            const p=new Path2D("m1 2h4v5q1 2 2 3t2 3z m2 0s2 3 4 5");
            const data=p.getPathData();
            const copy=new Path2D(data);
            data[0].values[0]=99;
            path $p;
            path $copy;
            path $(new Path2D(data));
            path $(p.mapPoints((x,y)=>[x+1,y*2]));
        """)
        root = xml(src)
        self.assertEqual(root[0].get("d"), "m1 2h4v5q1 2 2 3t2 3z m2 0s2 3 4 5")
        self.assertEqual(root[1].get("d"), "m1 2 h4 v5 q1 2 2 3 t2 3 z m2 0 s2 3 4 5")
        self.assertTrue(root[2].get("d").startswith("m99 2"))
        self.assertEqual(root[3].get("d"),
                         "M2 4 L6 4 L6 14 Q7 18 8 20 Q9 22 10 26 Z M4 4 C4 4 6 10 8 14")

    def test_path_animation_and_arc_roundtrip(self):
        src = document("""
            const p=new Path2D([{type:"M",values:[0,0]},{type:"L",values:[4,4]}]);
            const q=p.mapPoints((x,y)=>[x,y+1]);
            const arc=new Path2D("M0 0A4 5 0 1 0 9 8");
            !timeline dur=1s samples=2 {
              path $p {animate d values=$(t=>p.mapPoints((x,y)=>[x,y+t]));}
              path $p {animate d values=$([p,q]);}
              path $p {animate d from=$p to=$q;}
              g {animateMotion path=$(new Path2D(arc.getPathData()));}
            }
        """)
        root = xml(src, strict_svg=True)
        self.assertEqual(root[0][0].get("values"), "M0 0 L4 4;M0 0.5 L4 4.5;M0 1 L4 5")
        self.assertEqual(root[1][0].get("values"), "M0 0 L4 4;M0 1 L4 5")
        self.assertEqual(root[2][0].get("to"), "M0 1 L4 5")
        self.assertEqual(root[3][0].get("path"), "M0 0 A4 5 0 1 0 9 8")
        self.assertEqual(compile_svg(format_source(src, True)), compile_svg(src))

    def test_invalid_path_edits(self):
        for expr in [
            'new Path2D([{type:"M",values:[1]}])',
            'new Path2D([{type:"M",values:[0,NaN]}])',
            'new Path2D("M0 0 A1 2 0 0 1 3 4").mapPoints((x,y)=>[x,y])',
            'new Path2D("M0 0").mapPoints(x=>[x])',
            'new Path2D("M0 0").mapPoints(x=>[x,Infinity])',
        ]:
            with self.subTest(expr=expr), self.assertRaises(VelaError):
                compile_svg(document(f"const p={expr};"))
