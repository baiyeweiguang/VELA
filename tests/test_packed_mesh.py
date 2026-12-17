"""Packed JS geometry uses the same rendering rules as nested arrays."""

import json
import shutil
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, FileModules, VelaError


NODE = shutil.which("node")
if NODE and subprocess.run([NODE, "-e", "process.exit(require('node:module').registerHooks ? 0 : 1)"],
                           capture_output=True, timeout=10).returncode:
    NODE = None


def packed(kind, items):
    names = {"d": "Float64Array", "f": "Float32Array", "H": "Uint16Array", "I": "Uint32Array"}
    return f"new {names[kind]}({json.dumps(items)})"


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


def plain(body):
    return Compiler(HEADER + "const g=" + json.dumps(PLAIN) + ";" + body).compile()


@unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
class PackedMeshTests(unittest.TestCase):
    def build(self, body, shape):
        # Exercise the real bridge, including type tags, endianness and packed strides.
        fields = [key + ":" + (v if isinstance(v, str) else json.dumps(v)) for key, v in shape.items()]
        with TemporaryDirectory() as folder:
            entry = Path(folder, "main.vela")
            module = Path(folder, "model.mjs")
            module.write_text("export function square(){return {" + ",".join(fields) + "}}", encoding="utf-8")
            source = HEADER + 'import {square} from "./model.mjs"; const g=square();' + body
            entry.write_text(source, encoding="utf-8")
            return Compiler(source, modules=FileModules(entry), node=NODE).compile()

    def compare(self, body, shape=PACKED):
        self.assertEqual(self.build(body, shape), plain(body))

    def test_textured_mesh_and_mixed_input(self):
        self.compare(ART)
        self.compare(ART.replace("...g", '...g transform="translate(2 0 0) scale(-1 1 1)"'))
        self.compare(ART, dict(PLAIN, vertices=PACKED["vertices"], edges=PACKED["edges"]))
        self.compare("""
            svg { !space3d {
                mesh $(g.vertices) $(g.faces) edges=$(g.edges) mode=wireframe;
                mesh vertices=$(g.vertices) faces=$(g.faces) transform="rotateX(45)" fill=#036;
            } }
        """, dict(PLAIN, faces=packed("H", [0, 1, 2, 0, 2, 3])))

    def test_group_materials_and_edge_order(self):
        self.compare("""
            svg { !space3d {
                mesh $(g.vertices) $(g.faces) edges=$(g.edges) stroke=navy
                     groups=$(g.groups) materials=$(["#abc","#f00"]);
            } }
        """)

    def test_kind_stride_topology_and_uv_errors(self):
        for key, value, message in (
            ("vertices", packed("I", [1, 2, 3]), "Float32Array"),
            ("vertices", packed("f", [1, 2]), "multiple of 3"),
            ("vertices", packed("d", [1e25, 0, 0]), "1e24"),
            ("faces", packed("f", [0, 1, 2]), "Uint16Array"),
            ("faces", packed("I", [0, 1]), "multiple of 3"),
            ("faces", packed("I", [0, 1, 0]), "repeat"),
            ("faces", packed("I", [0, 1, 2**32 - 1]), "integer"),
            ("faces", packed("I", [0, 1, 2, 0, 1, 4]), "integer"),
            ("faces", [[0., 1., 2.], [0., 1., 2., 1.]], "repeat"),
            ("edges", packed("I", [0]), "multiple of 2"),
            ("edges", packed("I", [1, 3]), "belong to a face"),
            ("groups", packed("H", [0]), "per face"),
            ("groups", [1.], "per face"),
            ("groups", packed("d", [1, 0]), "Uint16Array"),
            ("uv", packed("f", [0, 1, 0]), "multiple of 2"),
            ("uv", packed("f", [0, 1]), "per vertex"),
            ("uv", PLAIN["uv"][:-1], "per vertex"),
            ("uv", packed("f", [0, 0, 1, 0, 1, 1, 0, 2]), "in [0,1]"),
        ):
            with self.subTest(key=key, message=message):
                with self.assertRaises(VelaError) as caught:
                    self.build(ART, {**PACKED, key: value})
                self.assertEqual(caught.exception.code, "E_3D")
                self.assertIn(message, str(caught.exception))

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
            self.assertEqual(output, plain(ART))
