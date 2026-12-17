"""Check the complete std:3d interface, including calls outside !space3d."""

import json
import unittest
from itertools import product
from tempfile import TemporaryDirectory
from unittest.mock import patch
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError
from vela.incremental import IncrementalCompiler
from vela.space3d.extend.api import CURVE_METHODS, EXPORTS

from .test_motion import BACKENDS
from .test_native3d import NATIVE

SOURCE = """!vela 0.5;
import {box,sphere,cone,cylinder,icosahedron,torus,lathe,loft,sweep,surface,
        extrude,bezier,catmullRom,project,dot,cross,normalize} from "std:3d";
const a=[2,0,0], b=[0,3,0], c=[0,0,1];
const ring=[a,b,c];
const m=box(2,undefined,4);
const objects=[
  m, sphere(2,7,5), cone(.5,2,5), cylinder(2,3,6), icosahedron(1), torus(3,.5,9,7),
  lathe([[0,0],[2,1],[1,2]],7), loft([ring,ring.map(([x,y,z])=>[x,y,z+1])]),
  sweep(.15,ring,5), surface((u,v)=>[u,v,u*v],3,2),
  extrude([[0,0],[2,0],[2,2],[0,2]],.5),
  bezier(ring).getPointAt(0), catmullRom(ring).getPointAt(1),
  project({viewBox:[0,0,40,40]},b), dot(a,b), cross(a,b), normalize(c)
];
m.vertices[0][0]=9;
svg "0 0 40 40" data-value=$(JSON.stringify(objects)) {
  g data-p=$(JSON.stringify(camera.project(b)));
}
"""


@unittest.skipUnless(NATIVE, "native 3D extension required")
class ModelTests(unittest.TestCase):
    def test_native_dispatch_and_exact_values_with_each_vm(self):
        import _vela_native3d as native

        names = [
            "box", "sphere", "cone", "cylinder", "icosahedron", "torus", "lathe", "loft",
            "sweep", "surface", "extrude", "bezier", "catmullRom", "project", "dot", "cross", "normalize",
        ]
        self.assertEqual(set(EXPORTS), set(names))
        self.assertEqual(set(CURVE_METHODS), {
            "getLength", "getPointAt", "getTangentAt", "getFrameAt", "getSpacedPoints",
        })
        results = []
        for vm, numeric in product(BACKENDS, (False, True)):
            for renderer in ("python", "cpp"):
                with self.subTest(vm=vm, renderer=renderer, numeric=numeric):
                    c = Compiler(SOURCE, backend=vm, backend3d=renderer, numeric=numeric)
                    with patch.object(native, "model", wraps=native.model) as model:
                        out = c.compile()
                    calls = [call.args[2] for call in model.call_args_list]
                    # The numeric VM handles three vector calls directly. All
                    # other calls still have to reach the native model adapter.
                    direct = vm == "cpp" and numeric and hasattr(native, "VectorBlock")
                    expected = names[:-3] if direct else names
                    self.assertEqual(calls, expected + (["camera.project"] if renderer == "cpp" else []))
                    report = c.manifest(out)
                    self.assertEqual(report["numeric"]["vector_calls"], 3 if direct else 0)
                    info = report["backend3d"]
                    self.assertEqual((info["used"], info["stdlib"]), (renderer, "cpp"))
                    self.assertEqual(info["counters"]["scenes"], 0)
                    self.assertEqual(info["counters"]["model_calls"], len(names) + 1)
                    results.append((out, report["budget_used"]))
        self.assertTrue(all(result == results[0] for result in results))

        # Check each shape in call order independently of dispatch and VM parity.
        root = ET.fromstring(results[0][0])
        objects = json.loads(root.get("data-value"))
        self.assertEqual(
            [(len(m["vertices"]), len(m["faces"]), len(m.get("edges", []))) for m in objects[:11]],
            [(8, 6, 0), (30, 35, 0), (6, 6, 0), (12, 8, 0), (12, 20, 0), (63, 63, 0),
             (15, 14, 0), (6, 3, 0), (15, 20, 25), (12, 12, 17), (8, 6, 12)],
        )
        self.assertEqual(objects[0]["vertices"][0], [9, -1, -2])
        self.assertEqual(objects[11:13], [[2, 0, 0], [0, 0, 1]])
        self.assertEqual(objects[13], json.loads(root[0].get("data-p")))
        self.assertEqual(objects[14:], [0, [0, 0, 6], [0, 0, 1]])

    def test_validation_order_and_budget(self):
        def failure(call, **options):
            name = call.partition("(")[0]
            prefix = f'!vela 0.5; import {{{name}}} from "std:3d"; const shape='
            c = Compiler(prefix + call + "; svg;", backend="python", limits=Limits(**options))
            with self.assertRaises(VelaError) as result:
                c.compile()
            error = result.exception
            self.assertEqual(error.offset, len(prefix) + call.index("("))
            return error

        for call, message in [
            ("box(1,2,3,4)", "box expects 0 to 3 arguments, got 4"),
            ("lathe([[0,0],[0,1]])", "Adjacent lathe profile points cannot coincide or both lie on the rotation axis"),
            ("lathe([[1,0],[1,1],[1,0]])", "A closed contour or path needs at least three points"),
            ("torus(1,1)", "The torus tube radius must be smaller than the major radius"),
            ("surface((u,v)=>[u,v],2,2)", "Expected an array of 3 coordinate components"),
            ("loft([[],[]])", "All loft rings must have the same vertex count and at least three vertices each"),
            ("sweep(1,[[0,0,0],[0,0,0]])", "A closed contour or path needs at least three points"),
        ]:
            with self.subTest(call=call):
                exc = failure(call)
                self.assertEqual((exc.code, str(exc)), ("E_TYPE", message))

        for call, options, metric, used in [
            # A lathe checks the face count before reading individual points.
            ("lathe([[0,0],[1,2],[0,null]],8)", {"array": 10}, "array", 16),
            ("sphere(1,128,64)", {"array": 1024}, "array", 8192),
            ("cone(1,1,48)", {"steps": 100}, "steps", 695),
            ("torus(2,1,4096,4096)", {"allocation": 10000, "array": 1 << 25}, "allocation", 524956),
        ]:
            with self.subTest(call=call):
                exc = failure(call, **options)
                self.assertEqual(exc.code, "E_BUDGET")
                budget = exc.details["budget"]
                self.assertEqual((budget["metric"], budget["used"], budget["limit"]),
                                 (metric, used, options[metric]))

    def test_cached_module_constants_respect_model_backend(self):
        import _vela_native3d as native

        lib = '!vela 0.5; import {box} from "std:3d"; export const m=box();'
        src = '!vela 0.5; import {m} from part; svg data-size=$(m.vertices.length);'
        with TemporaryDirectory() as directory:
            for engine, hits in [("python", 0), ("cpp", 0), ("cpp", 1)]:
                vm = IncrementalCompiler(src, directory, backend3d=engine, modules={"part.vela": lib})
                with patch.object(native, "model", wraps=native.model) as model:
                    out = vm.compile()
                self.assertEqual(model.call_count, 1 - hits)
                vm.store.commit()
                self.assertEqual(vm.store.stats["module_const_hits"], hits)
                info = vm.manifest(out)["backend3d"]
                self.assertEqual((info["used"], info["stdlib"]), (engine, "cpp"))
                self.assertEqual(vm.backend3d.counters["model_calls"], 1)
