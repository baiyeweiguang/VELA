"""Check the extrusion contract through ordinary std:3d imports."""

import json
import unittest
from .spatial import LIB
from collections import Counter
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg

# Preserve source-byte accounting after adding the mandatory SVG suffix.
HEADER = 'vela! 0.5;import{extrude} from "std:3d";'


def xml(source, **options):
    return ET.fromstring(compile_svg(source, strict_refs=True, **options))


def mesh(profile):
    root = xml(
        HEADER + f"const m=extrude({profile},2);svg! {{g! result=$(JSON.stringify(m));}}"
    )
    return json.loads(root[0].get("result"))


class ExtrudeTests(unittest.TestCase):
    def assert_solid(self, geom, n, area):
        vertices = geom["vertices"]
        self.assertEqual(len(vertices), n * 2)
        # Physical edges only. Bridges and triangulation diagonals are internal.
        expected = len(geom["edges"])
        self.assertEqual(expected, 3 * n)
        self.assertEqual(len({tuple(sorted(e)) for e in geom["edges"]}), expected)
        directed = Counter()
        cap_area = [0.0, 0.0]
        for face in geom["faces"]:
            edges = list(zip(face, face[1:] + face[:1]))
            directed.update(edges)
            if all(i < n for i in face) or all(i >= n for i in face):
                signed = (
                    sum(
                        vertices[a][0] * vertices[b][1]
                        - vertices[b][0] * vertices[a][1]
                        for a, b in edges
                    )
                    / 2
                )
                top = face[0] >= n
                self.assertGreater(signed if top else -signed, 0)
                cap_area[top] += signed
        self.assertEqual(cap_area, [-area, area])
        for (a, b), count in directed.items():
            self.assertEqual((count, directed[b, a]), (1, 1))

    def test_array_and_svg_coordinates(self):
        rect = mesh("[[0,0],[3,0],[3,-2],[0,-2],[0,0]]")
        self.assert_solid(rect, 4, 6)
        self.assertEqual(len(rect["faces"]), 6)
        self.assertEqual(rect["vertices"][6], [3, -2, 2])
        self.assertEqual(rect, mesh('"M0 0h3v2H0z"'))
        self.assertEqual(rect, mesh('new Path2D("M0 0 3 0 3 2 0 2Z")'))

    def test_concavity_and_nested_holes(self):
        self.assert_solid(mesh("[[0,0],[4,0],[4,1],[1,1],[1,3],[0,3]]"), 6, 6)
        # Order and winding do not determine the fill of a ring.
        self.assert_solid(
            mesh('"M2 2H6V6H2Z M0 0H12V8H0Z M3 3H4V4H3Z M7 2H9V6H7Z"'),
            16,
            96 - 16 + 1 - 8,
        )
        self.assert_solid(
            mesh("[[[0,0],[5,0],[5,5],[0,5]],[[1,1],[2,2],[2,1]]]"), 7, 24.5
        )

        # Only the marker behind the hole and the eight authored edges show.
        drawing = xml(
            HEADER + LIB
            + """
            svg! "0 0 100 100" {
              stage! mode=ortho fx=10 fy=10 {
                mesh3! ...$(extrude("M-3 -3H3V3H-3Z M-1 -1H1V1H-1Z",1)) fill=teal stroke=navy;
                point3! 0 0 -1 r=2 fill=coral;
                point3! 2 0 -1 r=2 fill=red;
              }
            }
        """
        )
        self.assertIn("coral", [p.get("fill") for p in drawing])
        self.assertNotIn("red", [p.get("fill") for p in drawing])
        edges = [p.get("d") for p in drawing if p.get("stroke") == "navy"]
        self.assertEqual(sum(d.count("L") for d in edges), 8)

    def test_curves_preserve_corners_and_render(self):
        d = '"M-2 0 C-2 1 -1 2 0 2 A2 2 0 0 0 2 0 L0 -2Z"'
        data = mesh(d)
        self.assertEqual(data, mesh(f"new Path2D({d})"))
        for p in [[0, -2, 0], [2, 0, 0], [0, 2, 2]]:
            self.assertIn(p, data["vertices"])
        scene = HEADER + LIB + 'svg! "0 0 200 200" { stage! eye=$([4,3,8]) {'
        result = xml(
            scene + f"mesh3! ...$(extrude({d},1)) fill=#a33277 stroke=navy; }} }}",
            strict_svg=True,
        )
        self.assertTrue(any(e.get("stroke") == "navy" for e in result.iter()))

    def test_reject_invalid_shapes(self):
        for args in (
            "[],1",
            "[[0,0],[1,0],[2,0]],1",
            "[[0,0],[1,1],[0,1],[1,0]],1",
            "[[0,0],[1,0],[1,1],[1,0],[0,1]],1",
            '"M0 0H4V4H0",1',
            '"M0 0H4V4H0Z M1 0H2V1H1Z",1',
            '"M0 0H4V4H0Z M3 1H6V2H3Z",1',
            '"M0 0H4V4H0Z",0',
            '"M0 0H4V4H0Z",-1',
            '"M0 0Z",1',
        ):
            with self.subTest(args=args), self.assertRaises(VelaError) as caught:
                compile_svg(HEADER + f"const m=extrude({args});svg! {{}}")
            self.assertEqual(caught.exception.code, "E_TYPE")

    def test_limits(self):
        src = HEADER + 'const m=extrude("M0 0H3V2H0Z",2);svg! {}'
        for metric, limit in [("array", 11), ("steps", 100), ("allocation", 4000)]:
            with self.subTest(metric=metric), self.assertRaises(VelaError) as caught:
                compile_svg(src, limits=Limits(**{metric: limit}))
            self.assertEqual(caught.exception.details["budget"]["metric"], metric)
