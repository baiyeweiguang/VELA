"""Projection charts for the std:3d UV adapter."""

import json
import unittest
from itertools import pairwise
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg

from .test_dynamic3d import BACKENDS
from .test_native3d import NATIVE

HEADER = '!vela 0.5; import {uv,box,cylinder,cone,sphere,torus,extrude} from "std:3d";'


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class UVTests(unittest.TestCase):
    def test_contours_ignore_texture_seams(self):
        def paths(kind, textured):
            source = HEADER + """
                const m=box(3);
                svg "0 0 200 200" { !space3d eye="4 3 8" {
                  mesh ...OBJECT groups=$([0,1,2,3,4,5]) stroke=red contours=KIND BODY
                } }
            """
            source = (source.replace("OBJECT", "(uv(m))" if textured else "m")
                      .replace("KIND", kind).replace("BODY", "{}" if textured else ";"))
            root = ET.fromstring(compile_svg(source, backend3d="cpp", strict_svg=True))
            return [node.get("d") for node in root if node.get("stroke") == "red"]

        for mode in ("border", "silhouette", "crease", "material"):
            with self.subTest(mode=mode):
                baseline = paths(mode, False)
                self.assertEqual(bool(baseline), mode != "border")
                self.assertEqual(paths(mode, True), baseline)

    def render(self, body):
        outputs = [
            compile_svg(HEADER + body, backend=vm, backend3d=renderer,
                        strict_svg=True, strict_refs=True)
            for vm, renderer in BACKENDS
        ]
        self.assertTrue(all(output == outputs[0] for output in outputs))
        return ET.fromstring(outputs[0])

    def chart(self, expr):
        root = self.render(f"const g=uv({expr});svg data-m=$(JSON.stringify(g));")
        mesh = json.loads(root.get("data-m"))
        coords = mesh["uv"]
        self.assertEqual(len(coords), len(mesh["vertices"]))
        self.assertTrue(all(0 <= c <= 1 for pair in coords for c in pair))
        for face in mesh["faces"]:
            x, y = coords[face[0]]
            for i, j in pairwise(face[1:]):
                a, b = coords[i]
                c, d = coords[j]
                self.assertNotEqual((a - x) * (d - y), (b - y) * (c - x))
        return mesh

    def test_box_per_side_preserves_logical_edges(self):
        mesh = self.chart("box(2,4,6)")
        self.assertEqual(mesh, self.chart('box(2,4,6),"box"'))
        self.assertEqual((len(mesh["vertices"]), len(mesh["edges"])), (24, 12))
        for face in mesh["faces"]:
            self.assertCountEqual(
                [mesh["uv"][i] for i in face], [[0, 0], [1, 0], [0, 1], [1, 1]]
            )
        before = self.render("""
        const a={...box(),groups:[4,4,5,5,2,2],edges:[[3,0]]};
        const g=uv(a);
        const [i,j]=g.edges[0];
        const keep=[g.vertices[i].slice(),g.vertices[j].slice(),g.groups.slice(),g.edges.length];
        g.groups[0]=1; g.vertices[0][0]=99; g.faces[0][0]=17; g.edges[0][0]=45;
        svg data-keep=$(JSON.stringify(keep)) data-input=$(JSON.stringify(a));
        """)
        g = json.loads(before.get("data-input"))
        self.assertNotIn("uv", g)
        self.assertEqual((g["faces"][0][0], g["vertices"][0][0]), (0, -0.5))
        self.assertEqual(g["edges"], [[3, 0]])
        self.assertEqual(json.loads(before.get("data-keep")),
                         [g["vertices"][3], g["vertices"][0], [4, 4, 5, 5, 2, 2], 1])

    def test_seams_poles_and_caps(self):
        for spec, mode, count, edges in (
            ("cylinder(1,2,8)", "cylinder", 34, 24),
            ("cone(1,2,8)", "cylinder", 25, 16),
            ("sphere(1,8,4)", "sphere", 43, 56),
        ):
            with self.subTest(spec=spec):
                g = self.chart(spec)
                self.assertEqual(g, self.chart(f'{spec},"{mode}"'))
                self.assertEqual((len(g["vertices"]), len(g["edges"])), (count, edges))
                for face in g["faces"]:
                    u = [g["uv"][i][0] for i in face]
                    if len(face) == 8:
                        self.assertEqual((min(u), max(u)), (0, 1))
                        continue
                    self.assertAlmostEqual(max(u) - min(u), 1 / 8)
                    if len(face) == 3:
                        self.assertAlmostEqual(sorted(u)[1], (min(u) + max(u)) / 2)
        # Both angular seams must be split, also for odd sample counts.
        g = self.chart("torus(2,.4,7,5)")
        self.assertEqual((len(g["vertices"]), len(g["edges"])), (48, 70))
        for face in g["faces"]:
            for axis, n in enumerate((7, 5)):
                values = [g["uv"][i][axis] for i in face]
                self.assertAlmostEqual(max(values) - min(values), 1 / n)

    def test_subtree_uses_generated_uv_without_raster_images(self):
        for expr in ("box(2)", "cylinder(1,2,6)", "sphere(1,6,3)", "torus(1,.3,6,4)",
                     'extrude("M0 0H2V1H1V2H0Z",1)'):
            with self.subTest(expr=expr):
                root = self.render(f"""
                svg "0 0 200 160" {{
                  !space3d eye="3 4 8" mode=ortho fx=27 fy=27 {{
                    mesh ...(uv({expr})) viewBox="0 0 20 20" stroke=navy {{
                      circle 10 10 5 id=motif fill=red;
                    }}
                  }}
                }}""")
                self.assertTrue(root.findall(".//{*}use"))
                self.assertEqual(len(root.findall(".//*[@id='motif']")), 1)
                self.assertFalse(root.findall(".//{*}image"))

    def test_invalid_inputs_and_output_budget(self):
        for args in ("", "null", "{}", "box(),1", 'box(),"plane"',
                     "{vertices:[[0,0,0],[1,0,0],[2,0,0]],faces:[[0,1,2]]}"):
            with self.subTest(args=args), self.assertRaises(VelaError) as caught:
                compile_svg(HEADER + f"const g=uv({args});svg;")
            self.assertEqual(caught.exception.code, "E_TYPE")
        with self.assertRaises(VelaError) as caught:
            compile_svg(HEADER + "const g=uv(box());svg;", limits=Limits(array=23))
        self.assertEqual(caught.exception.details["budget"]["metric"], "array")
