"""Seams, winding, SVG line work and callback semantics of std:3d surfaces."""

import json
import math
import unittest
from collections import Counter
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg
from vela.space3d.core.geometry import dot, normal

from .test_dynamic3d import BACKENDS
from .test_native3d import NATIVE

HEADER = '!vela 0.5; import {lathe,loft,sweep,surface} from "std:3d";'


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class SurfaceTests(unittest.TestCase):
    def render(self, body):
        outputs = [
            compile_svg(HEADER + body, backend=vm, backend3d=renderer, strict_svg=True)
            for vm, renderer in BACKENDS
        ]
        self.assertTrue(all(out == outputs[0] for out in outputs))
        return ET.fromstring(outputs[0])

    def shape(self, expr, init=""):
        root = self.render(init + f"const m={expr}; svg data-m=$(JSON.stringify(m));")
        return json.loads(root.get("data-m"))

    def closed(self, mesh):
        edges = Counter()
        for f in mesh["faces"]:
            edges.update(zip(f, f[1:] + f[:1]))
        self.assertTrue(all(n == edges[j, i] == 1 for (i, j), n in edges.items()))

    def outward(self, mesh):
        for f in mesh["faces"]:
            points = [mesh["vertices"][i] for i in f]
            self.assertGreater(dot(normal(points, 0), points[0]), 0)

    def test_lathe_welds_poles_and_both_seams(self):
        mesh = self.shape("lathe([[0,-1],[1,0],[0,1]],8)")
        self.assertEqual((len(mesh["vertices"]), len(mesh["faces"])), (10, 16))
        self.outward(mesh)
        self.closed(mesh)
        ring = self.shape("lathe([[2,0],[1,1],[1,-1],[2,0]],6)")
        self.assertEqual(len(ring["vertices"]), 18)
        self.closed(ring)

    def test_loft_planar_rings_and_twisted_sections(self):
        init = "const base=[[1,0,0],[0,0,1],[-1,0,0],[0,0,-1]];"
        mesh = self.shape("loft([base,base.map(([x,y,z])=>[x,1,z])])", init)
        self.assertNotIn("edges", mesh)
        self.assertEqual(len(mesh["faces"]), 4)
        self.outward(mesh)
        twisted = self.shape("loft([base,base.map(([x,y,z])=>[x-z,1,z+x])])", init)
        self.assertEqual((len(twisted["edges"]), len(twisted["faces"])), (12, 8))
        self.outward(twisted)

    def test_sweep_winding_and_transport_around_closed_path(self):
        for profile in ("[[1,1],[-1,1],[-1,-1],[1,-1],[1,1]]", "[[1,-1],[-1,-1],[-1,1],[1,1]]"):
            mesh = self.shape(f"sweep({profile},[[0,0,0],[0,0,2]])")
            self.assertEqual(len(mesh["faces"]), 4)
            self.outward(mesh)
        path = [[0, 0, 0], [3, 0, 1], [4, 2, 0], [0, 2, 2], [0, 0, 0]]
        mesh = self.shape(f"sweep(.2,{path},6)")
        self.assertEqual(len(mesh["vertices"]), 24)
        for i, p in enumerate(mesh["vertices"]):
            self.assertAlmostEqual(math.dist(p, path[i // 6]), 0.2)
        self.closed(mesh)

    def test_surface_samples_once_in_row_order_and_copies_points(self):
        mesh = self.shape(
            "surface((u,v)=>{p[0]=u;p[1]=v;p[2]=i++;return p;},2,1)",
            "let i=0;const p=[0,0,0];",
        )
        self.assertEqual(mesh["vertices"], [[(i % 3) / 2, i // 3, i] for i in range(6)])
        self.assertEqual(mesh["faces"], [[0, 1, 4, 3], [1, 2, 5, 4]])
        torus = self.shape("""surface((u,v)=>{
          const a=u*2*Math.PI,b=v*2*Math.PI,r=2+Math.cos(b);
          return [r*Math.cos(a),Math.sin(b),r*Math.sin(a)];
        },6,4,{closedU:true,closedV:true})""")
        self.assertEqual((len(torus["vertices"]), len(torus["faces"])), (24, 24))
        self.closed(torus)

    def test_concave_cell_splits_on_interior_diagonal(self):
        mesh = self.shape("surface((u,v)=>[u*(1-.75*v),v*(1-.75*u),0],1,1)")
        self.assertEqual(mesh["faces"], [[0, 1, 3], [0, 3, 2]])
        self.assertNotIn([0, 3], mesh["edges"])

    def test_warped_cell_renders_without_diagonal(self):
        root = self.render("""svg "0 0 120 120" { !space3d {
          !camera 2 2 5;
          mesh ...(surface((u,v)=>[u,v,u*v],1,1)) stroke=blue;
        }}""")
        strokes = [p.get("d") for p in root if p.get("stroke") == "blue"]
        self.assertEqual(sum(path.count("L") for path in strokes), 4)

    def test_invalid_input_and_budget_before_sampling(self):
        for expr in (
            "lathe([[0,0],[0,1]])",
            "lathe([[-1,2],[1,3]])",
            "loft([[[0,0,0],[1,0,0],[0,1,0]],[]])",
            "sweep(.2,[[0,0,0],[0,0,0]])",
            "sweep(.2,[[0,0,0],[0,0,1],[0,0,0],[1,0,0]])",
            "sweep([[1,0],[2,0],[3,0]],[[0,0,0],[0,0,2]])",
            "surface((u,v)=>[u,v],2,2)",
            "surface(0,1,1)",
            "surface((u,v)=>[u,v,0],1,1,{closedU:true})",
            "surface((u,v)=>[u,v,0],2,2,{closed:true})",
            "surface((u,v)=>[u,u?1-v:v,0],1,1)",
            "surface((u,v)=>[0,0,0],1,1)",
        ):
            with self.subTest(expr=expr):
                with self.assertRaises(VelaError) as cm:
                    compile_svg(HEADER + f"const m={expr};svg;")
                self.assertEqual(cm.exception.code, "E_TYPE")
        with self.assertRaises(VelaError) as cm:
            compile_svg(
                HEADER + "const m=surface(()=>bad(),20,20);svg;", limits=Limits(array=400)
            )
        self.assertEqual(cm.exception.code, "E_BUDGET")
