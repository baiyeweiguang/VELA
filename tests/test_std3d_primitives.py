"""Geometry contracts and public VM behavior for the std:3d solids."""

import json
import math
import unittest
from collections import Counter
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg

HEADER = 'vela! 0.5; import {box,sphere,cylinder,cone,torus,icosahedron} from "std:3d";'


def dot(a, b):
    return sum(x * y for x, y in zip(a[:3], b[:3], strict=True))


def sub(a, b):
    return tuple(x - y for x, y in zip(a[:3], b[:3], strict=True))


def cross(a, b):
    x, y, z = a[:3]
    u, v, w = b[:3]
    return y * w - z * v, z * u - x * w, x * v - y * u


class PrimitiveTests(unittest.TestCase):
    def test_closed_oriented_meshes(self):
        cases = (
            ("box", 8, 6),
            ("sphere", 24 * 11 + 2, 24 * 12),
            ("cylinder", 48, 26),
            ("cone", 25, 25),
            ("torus", 36 * 16, 36 * 16),
            ("icosahedron", 12, 20),
        )
        for name, nv, nf in cases:
            with self.subTest(name=name):
                source = HEADER + f"svg! data-mesh=$(JSON.stringify({name}()));"
                mesh = json.loads(ET.fromstring(compile_svg(source)).get("data-mesh"))
                vs, fs = mesh["vertices"], mesh["faces"]
                self.assertEqual((len(vs), len(fs)), (nv, nf))
                self.assertEqual(len(set(map(tuple, vs))), nv)
                self.assertTrue(all(type(x) in (float, int) for row in vs + fs for x in row))
                edges = Counter()
                for face in fs:
                    edges.update(zip(face, face[1:] + face[:1]))
                    a, b, c, *rest = [vs[int(i)] for i in face]
                    normal = cross(sub(b, a), sub(c, a))
                    for p in rest:
                        self.assertAlmostEqual(dot(normal, sub(p, a)), 0)
                    # Torus normals point away from the major circle.
                    inside = (0, 0, 0)
                    if name == "torus":
                        r = math.hypot(a[0], a[2])
                        inside = (a[0] / r, 0, a[2] / r)
                    self.assertGreater(dot(normal, sub(a, inside)), 0)
                    if name == "icosahedron":
                        self.assertAlmostEqual(math.dist(a, b), 2)
                for (a, b), count in edges.items():
                    self.assertNotEqual(a, b)
                    self.assertEqual((count, edges[b, a]), (1, 1))

    def test_shapes_are_independent_js_values_and_drawable(self):
        source = (
            HEADER
            + """
          import * as d from "std:3d";
          const part=box(2,undefined,4), copy=box(2,2,4);
          part.vertices[0][0]=91;
          part.faces[0][0]=17;
          const pieces=[copy,sphere(1,6,2),cone(1,2,4),cylinder(1,2,4),
                        torus(1,.25,6,4),icosahedron(1)];
          svg! "0 0 100 100" {
            g! sizes=$(pieces.map(p=>p.vertices.length+"/"+p.faces.length).join())
              corner=$(copy.vertices[copy.faces[0][0]].join());
            for (const piece of pieces) {
              d.scene! camera=$({eye:[4,3,10]}) { d.mesh! $piece $({fill:"#23678a"}); }
            }
          }
        """
        )
        svg = compile_svg(source, strict_refs=True, strict_svg=True)
        root = ET.fromstring(svg)
        self.assertEqual(root[0].get("sizes"), "8/6,8/12,5/5,8/6,24/24,12/20")
        self.assertEqual(root[0].get("corner"), "-1,-1,-2")
        self.assertGreaterEqual(len(root.findall("{*}path")), 6)
        self.assertEqual(svg, compile_svg(source))

    def test_invalid_dimensions_and_counts(self):
        for call in (
            "box(1,2,3,4)",
            "box(false)",
            "sphere(1,5,1)",
            "sphere(1,3.5)",
            "cone(0)",
            "cylinder(1,-1)",
            "icosahedron(Infinity)",
            "torus(1,1)",
            "torus(1,.1,3,2)",
            "torus(1e24,1e23)",
            "cylinder(1,2,4097)",
        ):
            with self.subTest(call=call):
                with self.assertRaises(VelaError) as raised:
                    compile_svg(HEADER + "const shape=" + call + "; svg! {}")
                self.assertEqual(raised.exception.code, "E_TYPE")

    def test_size_checked_at_construction_even_when_not_drawn(self):
        for call in ("torus(1,.2,100,100)", "sphere(1,12,6)"):
            with self.subTest(call=call):
                with self.assertRaises(VelaError) as raised:
                    compile_svg(
                        HEADER + "const shape=" + call + "; svg! {}", limits=Limits(array=64)
                    )
                self.assertEqual(raised.exception.code, "E_BUDGET")
                self.assertEqual(raised.exception.details["budget"]["metric"], "array")
