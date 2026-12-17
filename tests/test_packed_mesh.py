"""Packed JS geometry uses the same renderer and modeling rules as nested arrays."""

import unittest
from array import array
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, Limits, VelaError
from vela.modules import FileModules
from vela.vm.binary import TypedArray
from vela.vm.runtime import Cell

from .test_dynamic3d import BACKENDS
from .test_native3d import NATIVE
from .test_node_bridge import NODE


def packed(kind, items):
    return TypedArray(kind, array(kind, items).tobytes())


PLAIN = {
    "vertices": [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]],
    "faces": [[0., 1., 2.], [0., 2., 3.]],
    "edges": [[1., 0.], [2., 3.]],
    "uv": [[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
    "groups": [1., 0.],
}
PACKED = {
    "vertices": packed("f", [0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0]),
    "faces": packed("I", [0, 1, 2, 0, 2, 3]),
    "edges": packed("H", [1, 0, 2, 3]),
    "uv": packed("d", [0, 0, 1, 0, 1, 1, 0, 1]),
    "groups": packed("I", [1, 0]),
}
HEADER = "!vela 0.5;\n"
ART = "svg { !space3d { mesh ...g stroke=navy { rect 0 0 1 1 fill=teal; } } }"
MODEL = 'import {transform,join,uv,faceNormal,raycast,bounds} from "std:3d";\n'


def compiler(body, shape, backend, renderer, **options):
    vm = Compiler(HEADER + body, backend=backend, backend3d=renderer, **options)
    vm.globals.update(g=Cell(shape), plain=Cell(PLAIN))
    return vm


class PackedMeshTests(unittest.TestCase):
    def compare(self, body, shape=PACKED, *, native=False):
        expected = compiler(body, PLAIN, "python", "cpp" if native else "python").compile()
        costs = set()
        for backend, renderer in BACKENDS:
            if native and renderer != "cpp":
                continue
            with self.subTest(backend=backend, renderer=renderer):
                vm = compiler(body, shape, backend, renderer)
                self.assertEqual(vm.compile(), expected)
                costs.add((vm.steps, vm.allocated))
        self.assertEqual(len(costs), 1)

    def test_textured_mesh_and_mixed_input(self):
        self.compare(ART)
        self.compare(ART, dict(PLAIN, vertices=PACKED["vertices"], edges=PACKED["edges"]))
        self.compare("""
            svg { !space3d {
                mesh $(g.vertices) $(g.faces) edges=$(g.edges) mode=wireframe;
                mesh vertices=$(g.vertices) faces=$(g.faces) transform="rotateX(45)" fill=#036;
            } }
        """, dict(PLAIN, faces=packed("H", [0, 1, 2, 0, 2, 3])))

    @unittest.skipUnless(NATIVE, "materials require the native renderer")
    def test_group_materials_and_edge_order(self):
        self.compare("""
            svg { !space3d {
                mesh $(g.vertices) $(g.faces) edges=$(g.edges) stroke=navy
                     groups=$(g.groups) materials=$(["#abc","#f00"]);
            } }
        """, native=True)

    def test_kind_stride_topology_and_uv_errors(self):
        for key, value, message in (
            ("vertices", packed("I", [1, 2, 3]), "Float32Array"),
            ("vertices", packed("f", [1, 2]), "multiple of 3"),
            ("vertices", packed("d", [1e25, 0, 0]), "1e24"),
            ("faces", packed("f", [0, 1, 2]), "Uint16Array"),
            ("faces", packed("I", [0, 1]), "multiple of 3"),
            ("faces", packed("I", [0, 1, 0]), "repeat"),
            ("faces", packed("I", [0, 1, 2**32 - 1]), "integer"),
            ("edges", packed("I", [0]), "multiple of 2"),
            ("edges", packed("I", [1, 3]), "belong to a face"),
            ("groups", packed("H", [0]), "per face"),
            ("groups", packed("d", [1, 0]), "Uint16Array"),
            ("uv", packed("f", [0, 1, 0]), "multiple of 2"),
            ("uv", packed("f", [0, 0, 1, 0, 1, 1, 0, 2]), "in [0,1]"),
        ):
            for backend, renderer in BACKENDS:
                with self.subTest(key=key, message=message, backend=backend, renderer=renderer):
                    vm = compiler(ART, {**PACKED, key: value}, backend, renderer)
                    with self.assertRaises(VelaError) as caught:
                        vm.compile()
                    self.assertEqual(caught.exception.code, "E_3D")
                    self.assertIn(message, str(caught.exception))

    def test_charge_before_expansion_at_the_named_field(self):
        body = "svg { !space3d { mesh vertices=$(g.vertices) faces=$(g.faces); } }"
        shape = dict(PACKED, vertices=packed("d", [1, 2, 3] * 1000))
        for metric in ("steps", "allocation", "array"):
            for backend, renderer in BACKENDS:
                with self.subTest(metric=metric, backend=backend, renderer=renderer):
                    vm = compiler(body, shape, backend, renderer, limits=Limits(**{metric: 2048}))
                    with self.assertRaises(VelaError) as caught:
                        vm.compile()
                    error = caught.exception
                    self.assertEqual(error.code, "E_BUDGET")
                    self.assertEqual(error.offset, vm.source.index("vertices="))
                    self.assertEqual(error.details["budget"]["metric"], metric)

    @unittest.skipUnless(NATIVE, "std:3d requires the native extension")
    def test_model_queries_and_operations(self):
        self.compare(MODEL + """
            const m=transform(g,[-1,0,0,0, 0,1,0,0, 0,0,1,0, 2,0,0,1]);
            const pieces=join([g,plain,g,m]);
            svg out=$(JSON.stringify([bounds({...g,faces:0}),faceNormal(g,0),faceNormal(m,1),
                raycast(g,[.2,.4,2],[0,0,-1]),uv(g),pieces]));
        """)

    @unittest.skipUnless(NATIVE, "std:3d requires the native extension")
    def test_face_normal_reads_only_the_selected_face(self):
        body = MODEL + """
            let z=0;
            for(let i=0;i<16;i++){z+=faceNormal(g,1)[2];}
            svg out=$z;
        """
        # Even a single full expansion of any field exceeds this budget.
        n = 8192
        large = {k: TypedArray(v.kind, v.data * n) for k, v in PACKED.items()}
        large["faces"] = packed("I", [0, 1, 2, 0, 3, 2] * n)
        quad = [[0., 1., 2.], [0., 3., 2., 1.]]
        for shape in (large, dict(vertices=PLAIN["vertices"], faces=large["faces"]),
                      dict(vertices=large["vertices"], faces=quad), dict(PLAIN, faces=quad)):
            vm = compiler(body, shape, "python", "python", limits=Limits(steps=4096, allocation=65536))
            self.assertIn(b'out="-16"', vm.compile())

    @unittest.skipUnless(NATIVE, "std:3d requires the native extension")
    def test_face_normal_validates_selected_indices_and_optional_field_lengths(self):
        body = MODEL + "svg out=$(faceNormal(g,1)[2]);"
        for key, value in (
            ("faces", packed("I", [0, 1, 2, 0, 1, 4])),
            ("faces", [[0., 1., 2.], [0., 1., 2., 1.]]),
            ("edges", packed("H", [1])),
            ("uv", packed("f", [0, 1])), ("uv", PLAIN["uv"][:-1]),
            ("groups", packed("I", [0])), ("groups", [1.]),
        ):
            with self.subTest(key=key, value=value):
                vm = compiler(body, {**PACKED, key: value}, "python", "python")
                with self.assertRaises(VelaError) as caught:
                    vm.compile()
                self.assertIn(caught.exception.code, ("E_TYPE", "E_3D"))
                self.assertEqual(caught.exception.offset, vm.source.index("(g,1)"))

    @unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
    def test_js_geometry_spread(self):
        with TemporaryDirectory() as folder:
            entry = Path(folder, "main.vela")
            Path(folder, "model.mjs").write_text("""
                export function square() {
                    return {
                        vertices:new Float64Array([9,0,0,0,1,0,0,1,1,0,0,1,0]).subarray(1),
                        faces:new Uint16Array([0,1,2,0,2,3]),
                        edges:new Uint32Array([1,0,2,3]),
                        uv:new Float32Array([0,0,1,0,1,1,0,1]),
                        groups:new Uint16Array([1,0])
                    };
                }
            """, encoding="utf-8")
            source = HEADER + 'import {square} from "./model.mjs"; const g=square();' + ART
            entry.write_text(source, encoding="utf-8")
            output = Compiler(source, filename=str(entry), modules=FileModules(entry), node=NODE).compile()
            self.assertEqual(output, compiler(ART, PLAIN, "python", "python").compile())
