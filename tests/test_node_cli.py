"""End-to-end JavaScript opt-in, dependency accounting and image handoff."""

import json
import unittest
from base64 import b64encode
from contextlib import redirect_stderr
from hashlib import sha256
from io import BytesIO, StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler, VelaError
from vela.__main__ import main

from .test_image import PNG
from .test_modules import BACKENDS, HEADER
from .test_node_bridge import NODE

IMPORT = 'import {f} from "./lib.mjs";\n'
SOURCE = HEADER + IMPORT + 'svg data-x=$(f(3));'


class NodeCliTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve() / "project"
        self.root.mkdir()
        self.entry = self.root / "main.vela"
        self.js = self.root / "lib.mjs"
        self.js.write_bytes(b"export const f = x => x * 2")
        self.entry.write_bytes(SOURCE.encode())

    def cli(self, command, *args, error=None, stdin=False):
        source = "-" if stdin else str(self.entry)
        with redirect_stderr(StringIO()) as stderr, patch("sys.stdin") as stream:
            stream.buffer = BytesIO(self.entry.read_bytes())
            status = main([command, source, "--json-errors", *map(str, args)])
        message = stderr.getvalue()
        self.assertEqual(status, int(bool(error)), message)
        if error:
            diagnostic = json.loads(message)
            self.assertEqual(diagnostic["code"], error, message)
            return diagnostic
        self.assertEqual(message, "")

    def test_explicit_authority_and_no_implicit_runtime(self):
        with patch("subprocess.Popen") as launch:
            result = self.cli("check", error="E_NODE")
            self.assertIn("--node", result["message"])
            self.assertEqual(result["line"], 2)
            self.cli("check", "--node", "node", error="E_NODE")
            self.cli("check", "--node", self.js, "--no-imports", error="E_IMPORT_DISABLED")
            self.cli("check", "--node", self.js, stdin=True, error="E_IMPORT_DISABLED")
            with self.assertRaises(VelaError) as failure:
                Compiler(SOURCE, filename=str(self.entry), node=self.js).compile()
            self.assertEqual(failure.exception.code, "E_IMPORT_DISABLED")
            self.entry.write_bytes((HEADER + 'import {read} from "std:image"; svg;').encode())
            self.cli("check", "--node", self.js)
            launch.assert_not_called()

    def test_static_validation_precedes_execution(self):
        with patch("subprocess.Popen") as launch:
            self.entry.write_bytes((HEADER + IMPORT + 'import {g} from "./missing.vela"; svg;').encode())
            self.cli("check", "--node", self.js, error="E_IMPORT_NOT_FOUND")
            self.entry.write_bytes(SOURCE.replace("./lib.mjs", "../lib.mjs").encode())
            self.cli("check", "--node", self.js, error="E_IMPORT_PATH")
            self.entry.write_bytes(SOURCE.encode())
            node = self.root / "unused-node"
            self.cli("build", "--node", node, "-o", self.js, error="E_IMPORT_PATH")
            self.cli("check", "--node", node, "--max-source-bytes", len(SOURCE), error="E_BUDGET")
            self.cli("check", "--node", node, "--max-modules", "0", error="E_BUDGET")
            self.cli("check", "--node", node, "--max-module-depth", "0", error="E_BUDGET")
            launch.assert_not_called()

    @unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
    def test_stdin_project_and_direct_module_digest(self):
        report = self.root / "report.json"
        self.cli("check", "--node", NODE, "--module-root", self.root, "--manifest", report, stdin=True)
        result = json.loads(report.read_bytes())
        self.assertEqual([x["path"] for x in result["sources"]], ["<stdin>"])
        code = self.js.read_bytes()
        self.assertEqual(result["javascript"], [
            {"path": self.js.name, "size": len(code), "sha256": sha256(code).hexdigest()},
        ])
        self.assertEqual(result["budget_used"]["source_bytes"], len(SOURCE) + len(code))
        self.assertEqual(result["budget_used"]["modules"], 1)
        self.assertEqual(result["budget_used"]["module_depth"], 1)
        self.js.write_bytes(code.replace(b"2", b"3"))
        self.cli("check", "--node", NODE, "--module-root", self.root, "--manifest", report, stdin=True)
        self.assertNotEqual(json.loads(report.read_bytes())["project_sha256"], result["project_sha256"])

    @unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
    def test_round_trip_from_image_to_node_to_svg_and_html(self):
        (self.root / "input.png").write_bytes(PNG)
        self.js.write_text("""
            export async function f(input) {
                if (!Buffer.isBuffer(input)) throw Error("expected Buffer")
                const copy = new Uint8Array(input)
                input.fill(0)
                return {copy}
            }
        """)
        self.entry.write_text(HEADER + IMPORT + """
            import {read} from "std:image";
            const pixels=read("./input.png"), out=f(pixels);
            svg "0 0 80 80" {
                image 0 0 10 10 href=$pixels;
                !space3d {
                    plane -1 -1 0 2 2 {
                        image 0 0 2 2 href=$(out.copy);
                    }
                }
            }
        """)
        svg, html = self.root / "out.svg", self.root / "out.html"
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                flags = ("--node", NODE, "--strict-refs", "--strict-svg", "--backend", backend)
                self.cli("build", *flags, "-o", svg)
                self.assertEqual(svg.read_bytes().count(b"data:image/png;base64," + b64encode(PNG)), 2)
                self.cli("export", *flags, "-o", html)
                self.assertNotIn(b"lib.mjs", html.read_bytes())
                self.assertNotIn(b"input.png", html.read_bytes())

    @unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
    def test_javascript_error_in_library_keeps_both_locations(self):
        self.js.write_text('export const f = () => { throw Error("bad input") }')
        (self.root / "lib.vela").write_text(HEADER + IMPORT + "export const n=f(1);")
        self.entry.write_text(HEADER + 'import {n} from "./lib.vela"; svg data-n=$n;')
        detail = self.cli("check", "--node", NODE, error="E_NODE")
        self.assertEqual(Path(detail["file"]), self.root / "lib.vela")
        self.assertEqual(detail["line"], 3)
        self.assertIn("lib.mjs:1", detail["javascript_stack"])
        self.assertIn("bad input", detail["message"])
