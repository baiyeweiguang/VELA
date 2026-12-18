"""Ordinary SVG elements can sample complete 2D transforms on a timeline."""

import json
import math
import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg
from vela.svg.model import SVG

from .test_geometry_api import document


def compose_tracks(tracks):
    """Independent affine product of the emitted animation components."""
    a, b, c, d, e, f = 1, 0, 0, 1, 0, 0
    for kind, params in tracks:
        if kind == "translate":
            x, y = params
            e, f = a*x + c*y + e, b*x + d*y + f
        elif kind == "rotate":
            angle = math.radians(params[0])
            x, y = math.cos(angle), math.sin(angle)
            a, b, c, d = a*x + c*y, b*x + d*y, c*x - a*y, d*x - b*y
        elif kind == "scale":
            x, y = params
            a, b, c, d = a*x, b*x, c*y, d*y
        elif kind == "skewX":
            x = math.tan(math.radians(params[0]))
            c, d = c + a*x, d + b*x
        else:
            raise AssertionError(kind)
    return a, b, c, d, e, f


class TransformMotion(unittest.TestCase):
    def render(self, body):
        vm = Compiler(document(body), strict_svg=True)
        out = vm.compile()
        self.assertEqual(vm.byte_count, len(out))
        return ET.fromstring(out)

    def test_mutable_vector_and_prefixed_shape(self):
        root = self.render("""
            const v=[1,0,0,1,0,0];
            let calls=0;
            !timeline dur=4s begin=1s fill=freeze repeatCount=2 keyTimes=$([0,.25,.25,1]) {
              s:rect 1 2 10 20 xmlns:s="http://www.w3.org/2000/svg" xmlns="urn:other"
                transform=$((t,i)=>{calls++; v[4]=10+20*t; v[5]=i; return v;});
            }
            g data-count=$calls;
        """)
        self.assertEqual(root[1].get("data-count"), "4")
        self.assertEqual(
            root[0].get("transform"), "matrix(1 0 0 1 10 0)"
        )
        self.assertEqual(len(root[0]), 1)
        track = root[0][0]
        self.assertEqual(track.tag, f"{{{SVG}}}animateTransform")
        self.assertEqual(track.get("attributeName"), "transform")
        self.assertEqual(track.get("type"), "translate")
        self.assertEqual(track.get("values"), "10 0;15 1;15 2;30 3")
        self.assertEqual(track.get("keyTimes"), "0;0.25;0.25;1")
        self.assertEqual(track.get("dur"), "4s")
        self.assertEqual(track.get("begin"), "1s")
        self.assertEqual(track.get("fill"), "freeze")
        self.assertEqual(track.get("repeatCount"), "2")

    def test_rotations_and_pivots(self):
        root = self.render("""
            function rotate(a) {
              const c=Math.cos(a), s=Math.sin(a);
              return matrix([c,s,-s,c,0,0]);
            }
            !timeline samples=12 {
              g transform=$(t=>rotate(4*Math.PI*t)) { circle 2 3 1; }
              g transform=$(t=>rotate(-2*Math.PI*t));
            }
            !timeline samples=1 dur=2s {
              path "M0 0" transform=$(t=>`translate(3 4) rotate(${360*t} 1 2)`);
              circle 0 0 1 transform=$(t=>[1,0,0,1,3,4]);
            }
        """)
        for group, step in zip(root, (60, -30)):
            tracks = group.findall(f"{{{SVG}}}animateTransform")
            self.assertEqual([n.get("type") for n in tracks], ["rotate"])
            self.assertEqual(tracks[0].get("values"), ";".join(str(i * step) for i in range(13)))
            self.assertEqual(tracks[0].get("dur"), "8s")
        self.assertEqual([n.get("type") for n in root[2]], ["translate", "rotate"])
        self.assertEqual(root[2][1].get("values"), "0 1 2;360 1 2")
        self.assertEqual(len(root[3]), 0)
        self.assertEqual(
            root[3].get("transform"), "matrix(1 0 0 1 3 4)"
        )

    def test_authored_angle_precision_is_preserved(self):
        root = self.render("""
            !timeline samples=1 {
              g transform=$(t=>`rotate(${t*12.34567890123456})`);
              g transform=$(t=>matrix([1,t,-t,1,0,0]));
            }
        """)
        self.assertEqual(root[0][0].get("values"), "0;12.34567890123456")
        self.assertEqual(root[1][0].get("values"), "0;45")

    def test_order_and_reflection(self):
        root = self.render("""
            !timeline samples=2 dur=1s {
                g transform=$(t=>{
                  const c=Math.cos(Math.PI*t), s=Math.sin(Math.PI*t);
                  return matrix([c,s,-s,c,3,4])*matrix([2,0,3,3,0,0]);
                });
                g transform=$(t=>[1-2*t,0,0,1,0,0]);
            }
        """)
        self.assertEqual(
            [n.get("type") for n in root[0]], ["translate", "rotate", "skewX", "scale"]
        )
        self.assertEqual(
            [n.get("additive", "replace") for n in root[0]], ["replace", "sum", "sum", "sum"]
        )
        self.assertEqual(
            [n.get("values") for n in root[0]],
            ["3 4;3 4;3 4", "0;90;180", "45;45;45", "2 3;2 3;2 3"],
        )
        self.assertEqual([n.get("type") for n in root[1]], ["scale"])
        self.assertEqual(root[1][0].get("values"), "1 1;0 1;-1 1")

    def test_mixed_singular_and_reflected_matrices(self):
        values = [
            "translate(5) rotate(60)",
            [0, 0, -2, 3, 4, 5],
            [1, 2, 3, 6, 2, 3],
            [0, 0, 0, 0, 5, 8],
            [2, 5, 3, -7, 4, 9],
            "matrix(1 0 0 1 10 10)",
        ]
        g = self.render(
            f"const v={json.dumps(values)};"
            "!timeline dur=1s samples=5 {g transform=$((t,i)=>v[i]);}"
        )[0]
        for i, v in enumerate(values):
            expected = v
            if i == 0:
                expected = [.5, math.sqrt(3)/2, -math.sqrt(3)/2, .5, 5, 0]
            elif i == len(values)-1:
                expected = [1, 0, 0, 1, 10, 10]
            actual = compose_tracks(
                (n.get("type"), tuple(map(float, n.get("values").split(";")[i].split()))) for n in g
            )
            for x, y in zip(expected, actual, strict=True):
                self.assertAlmostEqual(x, y, places=11)

    def test_nested_matrix_query_interpolates_ancestor_components(self):
        group = self.render("""
            !timeline keyTimes=$([0,.25,1]) dur=4s {
              g transform=$(t=>`translate(${10*t}) rotate(${360*t})`) {
                !timeline samples=4 dur=4s {
                  circle 2 0 1 transform=$(t=>getCTM().inverse());
                }
              }
            }
        """)[0]
        circle = group.find(f"{{{SVG}}}circle")
        self.assertEqual(circle[0].get("values"), "0 0;0 2.5;5 0;0 -7.5;-10 0")
        self.assertEqual(circle[1].get("values"), "0;-90;-180;-270;-360")

    def test_long_svg_lists_are_compiled_as_matrices(self):
        group = self.render(
            "!timeline samples=2 {g transform=$(t=>`" + "translate(1) " * 500 + "scale(${1+t})`);}"
        )[0]
        self.assertEqual([n.get("type") for n in group], ["translate", "scale"])
        self.assertEqual(group[0].get("values"), "500 0;500 0;500 0")
        self.assertEqual(group[1].get("values"), "1 1;1.5 1.5;2 2")

    def test_invalid_sample_diagnostics(self):
        for expression in (
            "[1,2]",
            "[1,0,0,1,NaN,0]",
            '"bad(1)"',
            "matrix([1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,1,1])",
            "matrix([1,0,0,1,2,0]).T()",
            "missing",
        ):
            source = document(
                "!timeline keyTimes=$([0,.3,1]) {"
                f"g transform=$((t,i)=>i===1 ? {expression} : [1,0,0,1,0,0]);"
                "}"
            )
            with self.subTest(expression=expression), self.assertRaises(VelaError) as caught:
                compile_svg(source)
            d = caught.exception.diagnostic(source)
            self.assertEqual(d["attribute"], "transform")
            self.assertEqual((d["keyframe"], d["keyframe_count"], d["keyframe_time"]), (1, 3, 0.3))
            self.assertEqual(d["node"]["name"], "g")

    def test_clock_and_budgets(self):
        for body in (
            'g transform=$(t=>"rotate(0)");',
            '!timeline dur=indefinite {g transform=$(t=>"rotate(0)");}',
            '!timeline dur=1s {g xmlns="urn:foreign" transform=$(t=>"rotate(0)");}',
        ):
            with self.subTest(body=body), self.assertRaises(VelaError):
                compile_svg(document(body))
        for metric, limit in (("nodes", 2), ("array", 4), ("output", 120)):
            with self.subTest(metric=metric), self.assertRaises(VelaError) as caught:
                compile_svg(
                    document("!timeline samples=4 {g transform=$(t=>`rotate(${90*t})`);}"),
                    limits=Limits(**{metric: limit}),
                )
            self.assertEqual(caught.exception.details["budget"]["metric"], metric)
