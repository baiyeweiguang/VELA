"""Check explicit projections against the live camera, including edits and clipping."""

import json
import unittest
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg
from vela.incremental import IncrementalCompiler

from .test_motion import BACKENDS
from .test_native3d import NATIVE

HEADER = '!vela 0.5;\nimport {bounds,box,project} from "std:3d";\n'


@unittest.skipUnless(NATIVE, "std:3d requires the native extension")
class Std3dQueries(unittest.TestCase):
    def render(self, body):
        results = []
        for backend in BACKENDS:
            vm = Compiler(HEADER + body, backend=backend, strict_svg=True)
            results.append((vm.compile(), vm.steps, vm.allocated))
        self.assertEqual(results[0], results[-1])
        return ET.fromstring(results[0][0])

    def test_default_scale_has_one_binary64_value_on_every_host(self):
        root = self.render("""
          svg height=100 {
            g data-camera=$(camera.project([0,0,0])[2]) data-query=$(project({},[0,0,0])[2]);
          }
        """)
        self.assertEqual(root[0].get("data-camera"), "8.660254037844387")
        self.assertEqual(root[0].get("data-query"), "8.660254037844387")

    def test_local_bounds_are_independent_arrays(self):
        root = self.render("""
          const g=box(2,4,6);
          const a=bounds(g);
          g.vertices[0][0]=-3;
          const b=bounds(g);
          b.max[1]=10;
          svg data-a=$(JSON.stringify(a)) data-b=$(JSON.stringify(b)) data-y=$(g.vertices[2][1]);
        """)
        self.assertEqual(
            json.loads(root.get("data-a")),
            {
                "min": [-1, -2, -3],
                "max": [1, 2, 3],
                "size": [2, 4, 6],
                "center": [0, 0, 0],
            },
        )
        self.assertEqual(
            json.loads(root.get("data-b")),
            {
                "min": [-3, -2, -3],
                "max": [1, 10, 3],
                "size": [4, 4, 6],
                "center": [-1, 0, 0],
            },
        )
        self.assertEqual(root.get("data-y"), "2")

    def test_viewport_independence_and_clip(self):
        root = self.render("""
          const v={fx:100,fy:120,cx:100,cy:50,near:1,far:20};
          const outside=project(v,[20,0,0]);
          const small=project({...v,viewBox:"0 0 200 100"},[20,0,0]);
          const mid=project({viewBox:[10,20,240,100]},[0,0,0]);
          svg "0 0 200 100" {
            g data-p=$(JSON.stringify(project(v,[2,1,0])))
              data-clip=$(JSON.stringify([outside[5],small[5],project(v,[20,0,0])[5]]))
              data-mid=$(mid.slice(0,2).join())
              data-z=$(JSON.stringify([9.1,9,-10,-11].map(z=>project(v,[0,0,z])?.[3]??null)));
          }
        """)[0]
        self.assertEqual(json.loads(root.get("data-p")), [120, 38, 10, 10, 12, True])
        self.assertEqual(json.loads(root.get("data-clip")), [True, False, False])
        self.assertEqual(root.get("data-mid"), "130,70")
        self.assertEqual(json.loads(root.get("data-z")), [None, 1, 20, None])

    def test_same_math_without_reading_or_changing_scene(self):
        group = self.render("""
          const v={eye:[3,7,9],target:[1,2,3],up:[1,2,0],mode:"ortho"};
          const p=[2,1,-5];
          svg width=200 height=100 {
            const initial=camera.project(p);
            !space3d {
              !camera eye=$(v.eye) target=$(v.target) up=$(v.up);
              !intrinsic ortho;
            }
            const before=camera.project(p);
            const a=project({},p), b=project(v,p);
            g data-a=$(JSON.stringify(a)) data-initial=$(JSON.stringify(initial))
              data-b=$(JSON.stringify(b)) data-before=$(JSON.stringify(before))
              data-after=$(JSON.stringify(camera.project(p)));
          }
        """)[0]
        self.assertNotEqual(group.get("data-a"), group.get("data-b"))
        self.assertEqual(group.get("data-a"), group.get("data-initial"))
        self.assertEqual(group.get("data-b"), group.get("data-before"))
        self.assertEqual(group.get("data-before"), group.get("data-after"))

    def test_invalid_inputs_and_array_budget_at_call_site(self):
        for expr in (
            "bounds()",
            "bounds([])",
            "bounds({vertices:[]})",
            "bounds({vertices:[[0,1,2],[3,4,Infinity]]})",
            "project([],[0,1,2])",
            "project({fx:20},[0,0,0])",
            "project({viewBox:[0,0,0,100]},[0,0,0])",
            'project({viewBox:"0 0 100 100",f:1},[0,0,0])',
            'project({viewBox:"0 0 100 100",up:[0,0,1]},[0,0,0])',
            'project({viewBox:"0 0 100 100",mode:"invalid"},[0,0,0])',
            'project({viewBox:"0 0 100 100",mode:[]},[0,0,0])',
            'project({viewBox:"0 0 100 100",near:1,far:1},[0,0,0])',
            'project({viewBox:"0 0 100 100",fx:-1},[0,0,0])',
            'project({viewBox:"0 0 100 100"},[0,0,true])',
        ):
            with self.subTest(expr=expr):
                source = HEADER + "const bad=" + expr + ";svg;"
                with self.assertRaises(VelaError) as exc:
                    compile_svg(source)
                self.assertIn(exc.exception.code, ("E_TYPE", "E_3D"))
                self.assertEqual(exc.exception.diagnostic(source)["line"], 3)
        with self.assertRaises(VelaError) as exc:
            compile_svg(
                HEADER + "svg {const p=project({},[0,0,0]);}", limits=Limits(array=5)
            )
        self.assertEqual(exc.exception.details["budget"]["metric"], "array")

    def test_incremental_project_tracks_root_canvas(self):
        for backend in BACKENDS:
            with TemporaryDirectory() as directory:
                for width in (200, 300, 300):
                    source = f"""!vela 0.5; import {{project as screen}} from "std:3d";
                    function center() {{return screen({{}},[0,0,0]);}}
                    svg "0 0 {width} 100" {{const c=center();circle $(c[0]) $(c[1]) 5;}}"""
                    vm = IncrementalCompiler(source, directory, backend=backend)
                    result = vm.compile()
                    self.assertEqual(result, compile_svg(source, backend=backend))
                    self.assertEqual(
                        ET.fromstring(result)[0].get("cx"), str(width // 2)
                    )
                    vm.store.commit()
