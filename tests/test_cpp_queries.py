"""The native query path must match reference values, diagnostics and charges."""

import unittest

from vela import Compiler, Limits, VelaError

from .test_native3d import NATIVE

HEADER = '!vela 0.5;import {project,bounds,dot,cross,normalize} from "std:3d";'


@unittest.skipUnless(NATIVE, "native 3D extension required")
class QueryParityTests(unittest.TestCase):
    def compare(self, body, *, error=None, limits=None):
        def run(backend):
            vm = Compiler(HEADER + body, backend="python", backend3d=backend, limits=limits)
            if error:
                with self.assertRaises(VelaError) as caught:
                    vm.compile()
                exc = caught.exception
                self.assertEqual(exc.code, error)
                result = (exc.offset, str(exc), exc.details)
            else:
                result = vm.compile()
                self.assertEqual(vm.manifest(result)["backend3d"]["used"], backend)
            return result, vm.steps, vm.allocated

        self.assertEqual(run("python"), run("cpp"))

    def test_multiple_camera_rotations_on_nonuniform_frames(self):
        self.compare("""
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
        """)

    def test_live_and_independent_defaults(self):
        for canvas in ('width="310.25px"', 'height=100', '"10 15 220 125"'):
            with self.subTest(canvas=canvas):
                self.compare("svg " + canvas + """ {
                  const p=[40,8,0];
                  g data-q=$(JSON.stringify([
                    camera.project("1,2,3","-720.123"),
                    project({},p), project({mode:"ortho"},p),
                    project({viewBox:"10 0 300 150",eye:[3,4,10]},p)
                  ]));
                }""")

    def test_subnormal_direction_and_bounds(self):
        self.compare("""
          const x=normalize([5e-324,1e-323,5e-324]), y=[1,2,3];
          const b=bounds({vertices:[x,y,cross(x,y)]});
          svg data-v=$(JSON.stringify([dot(x,y),x,b]));
        """)

    def test_error_precedence_and_budget(self):
        for expr, code in [
            ('project({mode:"bad",eye:[0,0,0]},[1,2,3])', "E_3D"),
            ('project({up:[0,0,0],near:-1},[1,2,3])', "E_3D"),
            ('project({viewBox:"bad",fx:false},[0,0,0])', "E_TYPE"),
            ('project({viewBox:[0,1,2]},[0,0,0])', "E_TYPE"),
            ('camera.project("0 1 2","1rad")', "E_3D"),
            ('dot([1],[0,0,true])', "E_TYPE"),
        ]:
            with self.subTest(expr=expr):
                self.compare("svg { const p=" + expr + "; }", error=code)
        self.compare("svg {const p=project({},[0,0,0]);}", error="E_BUDGET", limits=Limits(array=5))
