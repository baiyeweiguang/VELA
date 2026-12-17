"""External calls run on every build, including read-only SVG cache lookups."""

import json
import os
import unittest
from base64 import b64decode
from contextlib import redirect_stderr
from hashlib import sha256
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory

from vela.__main__ import main

from .test_audio import BACKENDS
from .test_node_bridge import NODE

# One red and one blue pixel, with identical file sizes.
RED = b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAAD0lEQVR4AQEEAPv/AP8AAAMBAQCNHeWCAAAAAElFTkSuQmCC"
BLUE = b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAAD0lEQVR4AQEEAPv/AAAA/wEDAQB8wnTbAAAAAElFTkSuQmCC"


class InteropCacheTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)

    def write(self, file, body):
        Path(file).write_text("!vela 0.5;\n" + body, encoding="utf-8")

    def build(self, backend, *options, preview=False, error=None):
        args = ["build", "main.vela", "--backend", backend, "--manifest", "report.json",
                "--json-errors", "--stats", *options]
        if preview:
            args.extend(["-o", "preview.svg"])
        with redirect_stderr(StringIO()) as stderr:
            result = main(args)
        self.assertEqual(result, 1 if error else 0, stderr.getvalue())
        stats = json.loads(stderr.getvalue())
        if error:
            self.assertEqual(stats["code"], error)
            return
        path = Path("preview.svg" if preview else "build/main.svg")
        report = json.loads(Path("report.json").read_bytes())
        return path.read_bytes(), report, stats

    @unittest.skipUnless(NODE, "requires Node.js")
    def test_js_alias_in_initializer_function_and_nested_macro(self):
        self.write("main.vela", """
            import {first, value, draw} from stage;
            const again=value();
            svg data-first=$first data-again=$again {g {draw();} g {rect 1 2 3 4;}}
        """)
        self.write("stage.vela", """
            import {next as tick} from "./counter.mjs";
            const api = {get:tick};
            export function value(f=api.get){return f();}
            export const first=value();
            macro dot(x){circle $x 0 $(value());}
            export macro draw(){for(const x of [1,1]){dot(x);}}
        """)
        counter = """
            import {appendFileSync} from "node:fs";
            let n=0;
            export function next(){
                appendFileSync(new URL("./calls", import.meta.url), "x");
                return ++n;
            }
        """
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                Path("counter.mjs").write_text(counter)
                Path("calls").write_text("")
                for i, preview in enumerate((False, False, True), 1):
                    svg, before, stats = self.build(backend, "--node", NODE, preview=preview)
                    self.assertIn(b'data-first="1" data-again="2"', svg)
                    self.assertIn(b'r="4"', svg)
                    self.assertEqual(Path("calls").read_text(), "xxxx" * i)
                    if i > 1:
                        self.assertGreater(stats["visual_hits"], 0)
                Path("counter.mjs").write_text(counter.replace("n=0", "n=5"))
                changed, after, _ = self.build(backend, "--node", NODE, preview=True)
                self.assertNotEqual(before["project_sha256"], after["project_sha256"])
                self.assertIn(b'data-first="6" data-again="7"', changed)
                self.assertIn(b'r="9"', changed)
                self.build(backend, preview=True, error="E_NODE")

    def test_image_reads_register_resources_and_recheck_files(self):
        self.write("main.vela", """
            import {size, draw} from stage;
            svg data-size=$size {g {draw();} g {rect 1 2 3 4;}}
        """)
        self.write("stage.vela", """
            import {read as load} from "std:image";
            const files=[load];
            function asset(path){return files[0](path);}
            export const size=asset("./header.png").byteLength;
            macro stamp(){image href=$(asset("./icon.png"));}
            export macro draw(){g {stamp();}}
        """)
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                Path("header.png").write_bytes(b64decode(RED))
                for preview, color in ((False, RED), (False, RED), (True, BLUE), (False, BLUE)):
                    Path("icon.png").write_bytes(b64decode(color))
                    svg, report, _ = self.build(backend, preview=preview)
                    self.assertIn(b"data:image/png;base64," + color, svg)
                    self.assertEqual(
                        {item["path"]: item["sha256"] for item in report["images"]},
                        {"header.png": sha256(b64decode(RED)).hexdigest(),
                         "icon.png": sha256(b64decode(color)).hexdigest()},
                    )
                Path("header.png").unlink()
                self.build(backend, preview=True, error="E_IMAGE_PATH")
                self.build(backend, error="E_IMAGE_PATH")

    def test_image_cannot_be_overwritten_by_implicit_build_outputs(self):
        directory = Path("build/main")
        directory.mkdir(parents=True)
        for name in ("dep-graph.bin", "vela-products.json"):
            with self.subTest(name=name):
                image = directory / name
                image.write_bytes(b64decode(RED))
                self.write("main.vela", 'import {read} from "std:image";'
                           f'svg {{image href=$(read("./{image.as_posix()}"));}}')
                self.build("python", error="E_IMAGE_PATH")
                self.assertEqual(image.read_bytes(), b64decode(RED))

    def test_binary_inputs_use_content_and_binary_results_keep_identity(self):
        self.write("main.vela", """
            import {read} from "std:image";
            function wrap(data){return [data];}
            const icon=read("./icon.png"), box=wrap(icon);
            svg {g data-same=$(String(box[0]===icon)) {image href=$(box[0]);} g {rect 1 2 3 4;}}
        """)
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                Path("icon.png").write_bytes(b64decode(RED))
                self.build(backend)
                svg, before, stats = self.build(backend)
                self.assertIn(b'data-same="true"', svg)
                self.assertIn(RED, svg)
                self.assertEqual(stats["visual_hits"], 2)
                Path("icon.png").write_bytes(b64decode(BLUE))
                svg, after, stats = self.build(backend, preview=True)
                self.assertNotEqual(before["project_sha256"], after["project_sha256"])
                self.assertIn(BLUE, svg)
                self.assertEqual(stats["visual_hits"], 1)

    @unittest.skipUnless(NODE, "requires Node.js")
    def test_js_callbacks_reexecute_before_mix_and_projection_reuse(self):
        self.write("main.vela", """
            import {sample, position} from "npm:scene";
            svg "0 0 100 100" {
                !sound $(1/sampleRate) $(s=>sample());
                !space3d {line $(position()) 1 0 1 1 0;}
            }
        """)
        package = Path("node_modules/scene")
        package.mkdir(parents=True)
        (package / "package.json").write_text('{"exports":"./scene.mjs"}')
        scene = """
            import {appendFileSync} from "node:fs";
            const calls = new URL("./calls", import.meta.url);
            export function sample(){appendFileSync(calls, "s"); return 0.1;}
            export function position(){appendFileSync(calls, "p"); return -1;}
        """
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                (package / "calls").write_text("")
                (package / "scene.mjs").write_text(scene)
                self.build(backend, "--node", NODE)
                svg, before, stats = self.build(backend, "--node", NODE)
                self.assertEqual((package / "calls").read_text(), "spsp")
                self.assertEqual(stats.get("pcm_hits", 0), 0)
                self.assertEqual(stats["projection_hits"], 1)
                self.assertGreater(stats["mix_hits"], 0)
                (package / "scene.mjs").write_text(scene.replace("0.1", "0.2").replace("-1", "-2"))
                changed, after, _ = self.build(backend, "--node", NODE)
                self.assertNotEqual(svg, changed)
                self.assertNotEqual(before["audio"]["pcm_sha256"], after["audio"]["pcm_sha256"])
