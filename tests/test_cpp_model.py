"""Check the complete std:3d interface, including calls outside !space3d."""

import importlib.util
import unittest
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler, Limits, VelaError
from vela.incremental import IncrementalCompiler
from vela.std3d import FUNCTIONS

from .test_native3d import NATIVE

SOURCE = """!vela 0.5;
import {box,sphere,cone,cylinder,icosahedron,torus,lathe,loft,sweep,surface,
        extrude,project,bounds,dot,cross,normalize} from "std:3d";
const a=[2,0,0], b=[0,3,0], c=[0,0,1];
const ring=[a,b,c];
const m=box(2,undefined,4);
const objects=[
  m, sphere(2,7,5), cone(.5,2,5), cylinder(2,3,6), icosahedron(1), torus(3,.5,9,7),
  lathe([[0,0],[2,1],[1,2]],7), loft([ring,ring.map(([x,y,z])=>[x,y,z+1])]),
  sweep(.15,ring,5), surface((u,v)=>[u,v,u*v],3,2),
  extrude([[0,0],[2,0],[2,2],[0,2]],.5),
  project({viewBox:[0,0,40,40]},b), bounds(m), dot(a,b), cross(a,b), normalize(c)
];
m.vertices[0][0]=9;
svg "0 0 40 40" data-value=$(JSON.stringify(objects)) {
  g data-p=$(JSON.stringify(camera.project(a)));
}
"""


@unittest.skipUnless(NATIVE, "native 3D extension required")
class ModelTests(unittest.TestCase):
    def test_native_dispatch_and_exact_values_with_each_vm(self):
        import _vela_native3d as native

        def run(vm, engine):
            c = Compiler(SOURCE, backend=vm, backend3d=engine)
            out = c.compile()
            report = c.manifest(out)
            info = report["backend3d"]
            self.assertEqual(info["used"], engine)
            self.assertEqual(info["counters"]["scenes"], 0)
            self.assertEqual(info["counters"]["model_calls"], len(FUNCTIONS) + 1)
            return out, report["budget_used"]

        reference = run("python", "python")
        for vm in ("python", "cpp"):
            if vm == "cpp" and not importlib.util.find_spec("_vela_nativevm"):
                continue
            with self.subTest(vm=vm), patch.object(native, "model", wraps=native.model) as model:
                self.assertEqual(run(vm, "cpp"), reference)
                called = {call.args[2] for call in model.call_args_list}
                expected = {name.removeprefix("std:3d.") for name in FUNCTIONS}
                self.assertEqual(called, expected | {"camera.project"})

    def test_validation_order_and_budget(self):
        def failed(engine, body, options):
            src = SOURCE.split("const a=")[0] + f"const shape={body}; svg;"
            c = Compiler(src, backend="python", backend3d=engine, limits=Limits(**options))
            with self.assertRaises(VelaError) as result:
                c.compile()
            e = result.exception
            return e.offset, e.code, str(e), e.details, c.steps, c.allocated

        for call, options in [
            ("box(1,2,3,4)", {}), ("lathe([[0,0],[0,1]])", {}),
            ("torus(1,1)", {}), ("sphere(1,128,64)", {"array": 1024}),
            ("surface((u,v)=>[u,v],2,2)", {}), ("cone(1,1,48)", {"steps": 100}),
            ("loft([[],[]])", {}), ("sweep(1,[[0,0,0],[0,0,0]])", {}),
            ("torus(2,1,4096,4096)", {"allocation": 10000, "array": 1 << 25}),
        ]:
            with self.subTest(call=call):
                self.assertEqual(failed("cpp", call, options), failed("python", call, options))

    def test_cached_module_constants_respect_model_backend(self):
        lib = '!vela 0.5; import {box} from "std:3d"; export const m=box();'
        src = '!vela 0.5; import {m} from part; svg data-size=$(m.vertices.length);'
        with TemporaryDirectory() as directory:
            for engine, hits in [("python", 0), ("cpp", 0), ("cpp", 1)]:
                vm = IncrementalCompiler(src, directory, backend3d=engine, modules={"part.vela": lib})
                out = vm.compile()
                vm.store.commit()
                self.assertEqual(vm.store.stats["module_const_hits"], hits)
                self.assertEqual(vm.manifest(out)["backend3d"]["used"], engine)
                self.assertEqual(vm.backend3d.counters["model_calls"], 1)
