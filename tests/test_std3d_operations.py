"""Native mesh transforms, topology, face queries and ray intersections."""

import json
import math
import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError

from .test_motion import BACKENDS
from .test_native3d import NATIVE

HEADER = """!vela 0.5;
import {box, join, transform, faceNormal, raycast} from "std:3d";
const square={
  vertices:[[0,0,0],[1,0,0],[1,1,0],[0,1,0]],
  faces:[[0,1,2],[0,2,3]]
};
"""
MATRIX = "[-2,0,0,0, 1,3,0,0, 0,0,1,0, 5,1,-2,1]"


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class GeometryOperationsTests(unittest.TestCase):
    def evaluate(self, expr, setup=""):
        src = HEADER + setup + f"const result={expr}; svg data-v=$(JSON.stringify(result));"
        outputs = []
        for backend in BACKENDS:
            vm = Compiler(src, backend=backend, backend3d="python")
            outputs.append((vm.compile(), vm.steps, vm.allocated))
        self.assertEqual(outputs[0], outputs[-1])
        return json.loads(ET.fromstring(outputs[0][0]).get("data-v"))

    def test_transform_mirrors_winding_and_copies_every_array(self):
        original, result, n = self.evaluate("[g,b,faceNormal(b,0)]", """
            const g={...square,edges:[[1,0],[2,3]],groups:[9,3],uv:[[0,0],[1,0],[1,1],[0,1]]};
            const m=""" + MATRIX + """;
            const a=transform(g,m), b=transform(g,matrix(m));
            a.vertices[0][0]=99; a.faces[0][0]=99; a.edges[0][0]=99;
            a.uv[0][0]=99; a.groups[0]=99;
        """)
        self.assertEqual(original["vertices"][0], [0, 0, 0])
        self.assertEqual(result["vertices"], [[5, 1, -2], [3, 1, -2], [4, 4, -2], [6, 4, -2]])
        for key in ("faces", "edges", "uv", "groups"):
            self.assertNotIn(99, original[key] if key == "groups" else original[key][0])
            self.assertEqual(result[key], original[key])
        self.assertEqual(n, [0, 0, -1])

    def test_join_offsets_and_preserves_default_edges(self):
        result = self.evaluate("join([a,square,a])", "const a={...square,edges:[[1,0]],groups:[7,4]};")
        self.assertEqual(result["groups"], [0, 1, 2, 2, 3, 4])
        self.assertEqual(result["faces"][-2:], [[8, 9, 10], [8, 10, 11]])
        self.assertEqual(result["edges"],
                         [[1, 0], [4, 5], [5, 6], [6, 4], [6, 7], [7, 4], [9, 8]])
        uvmesh = self.evaluate("join([join([a,a]),a])",
                               "const a={...square,uv:[[0,0],[1,0],[1,1],[0,1]]};")
        self.assertNotIn("edges", uvmesh)
        self.assertEqual(uvmesh["groups"], [0, 0, 1, 1, 2, 2])
        self.assertEqual(uvmesh["uv"], [[0, 0], [1, 0], [1, 1], [0, 1]] * 3)

    def test_nearest_hit_two_sided_distance_and_ties(self):
        front, inside, edge, oblique, origin = self.evaluate("""[
          raycast(b,[0,0,3],[0,0,-9]), raycast(b,[0,0,0],[0,0,1]),
          raycast(square,[.5,.5,-3],[0,0,1]), raycast(b,[3,3,3],[-1,-1,-1]),
          raycast(square,[.3,.6,0],[0,0,-1])
        ]""", "const b=box(2);")
        self.assertEqual(front, {"point": [0, 0, 1], "distance": 2, "normal": [0, 0, 1], "faceIndex": 1})
        self.assertEqual(inside, {**front, "distance": 1})
        self.assertEqual(edge, {"point": [.5, .5, 0], "distance": 3, "normal": [0, 0, 1], "faceIndex": 0})
        self.assertAlmostEqual(oblique["distance"], math.sqrt(12))
        self.assertEqual(oblique["faceIndex"], 1)
        self.assertEqual(origin["distance"], 0)
        self.assertEqual(self.evaluate("""[
          raycast(square,[.5,.5,2],[0,0,1]), raycast(square,[.5,.5,1],[1,0,0]),
          raycast(square,[1.001,.5,1],[0,0,-1])
        ]"""), [None, None, None])

    def test_validation_and_limits(self):
        for call in (
            "transform(square)", "transform(square,[1,0,0,1,0,0])",
            "transform(square,[0,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1])", "join([])", "join([{}])",
            "join([square,{...square,uv:[[0,0],[1,0],[1,1],[0,1]]}])",
            "join([{...square,groups:[1]}])", "join([{...square,groups:[0,-1]}])",
            "join([{...square,edges:[[1,3]]}])", "join([{...square,uv:[[0,0]]}])",
            "faceNormal(square,2)", "faceNormal(square,.5)",
            "faceNormal({...square,faces:[[0,1,0]]},0)",
            "raycast(square,[0,0,1],[0,0,0])", "raycast(square,[0,0],[0,0,1])",
            "raycast({...square,faces:[[0,1,8]]},[0,0,1],[0,0,-1])",
        ):
            with self.subTest(call=call), self.assertRaises(VelaError) as caught:
                self.evaluate(call)
            self.assertIn(caught.exception.code, {"E_3D", "E_TYPE"})
        with self.assertRaises(VelaError) as caught:
            Compiler(HEADER + "const m=join([square,square]);svg;", limits=Limits(array=7)).compile()
        self.assertEqual(caught.exception.code, "E_BUDGET")
        self.assertEqual(caught.exception.details["budget"]["used"], 8)
