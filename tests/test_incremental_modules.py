"""Exercise incremental builds while only files imported by the entry change."""

import json
import os
import unittest
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, VelaError
from vela.__main__ import main
from vela.incremental import IncrementalCompiler

from .test_audio import BACKENDS

HEADER = "!vela 0.5;\n"


class IncrementalModuleTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        Path("src").mkdir()

    def write(self, name, code):
        Path(name).write_text(HEADER + code, encoding="utf-8")

    def build(self, *options, error=None):
        args = ["build", "src/main.vela", "--stats", "--json-errors"]
        with redirect_stderr(StringIO()) as stderr:
            result = main([*args, "--manifest", "report.json", *options])
        self.assertEqual(result, 1 if error else 0, stderr.getvalue())
        report = json.loads(stderr.getvalue())
        if error:
            self.assertEqual(report["code"], error)
        return report

    def products(self):
        svg = Path("build/src/main.svg").read_bytes()
        wav = Path("build/src/main.wav")
        return svg, wav.read_bytes() if wav.exists() else None

    def check(self, backend):
        options = ("--backend", backend, "--module-root", ".", "-O1")
        stats = self.build(*options)
        products = self.products()
        report = Path("report.json")
        actual = json.loads(report.read_bytes())
        self.assertTrue(self.build(*options, "--no-cache")["disabled"])
        self.assertEqual(products, self.products())
        full = json.loads(report.read_bytes())
        for key in ("sources", "project_sha256", "origins", "inspection", "budget_used"):
            self.assertEqual(actual[key], full[key], key)
        # Replaying PCM bypasses the audio kernel's per-run sample cache.
        for key, value in full["audio"].items():
            if key != "cache_hits":
                self.assertEqual(actual["audio"][key], value, key)
        return stats, actual

    def test_transitive_edit_and_relocated_origins(self):
        self.write(
            "src/main.vela",
            'import {badge} from icons; import {frame} from "./frame.vela";svg {badge();frame();}',
        )
        self.write(
            "src/icons.vela",
            'import {paint as ink} from "../palette.vela";'
            "export macro badge(){circle 2 2 1 fill=$(ink());}",
        )
        frame = "export macro frame(){rect 0 0 8 8 fill=none;}"
        palette = 'const color="red";export function paint(){return color;}'
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                # Same-length, private data change and an unrelated source location change.
                self.write("src/frame.vela", frame)
                self.write("palette.vela", palette)
                self.build("--backend", backend, error="E_IMPORT_PATH")
                _, before = self.check(backend)
                self.write("src/frame.vela", "// 边框\n" + frame)
                self.write("palette.vela", palette.replace("red", "tan"))
                stats, after = self.check(backend)
                self.assertEqual(stats["macro_hits"], 1)
                self.assertIn(b'fill="tan"', self.products()[0])
                self.assertEqual(before["source_sha256"], after["source_sha256"])
                self.assertNotEqual(before["project_sha256"], after["project_sha256"])
                self.assertEqual(after["origins"][-1]["line"], 3)
                self.assertEqual(Path(after["origins"][-1]["file"]).name, "frame.vela")

    def test_header_edit_updates_metadata_and_reuses_imported_macro(self):
        body = "import {dot} from shapes; svg{dot();}"
        self.write("src/main.vela", body)
        self.write("src/shapes.vela", "export macro dot(){circle 2 2 1;}")
        _, before = self.check("python")
        Path("src/main.vela").write_text("!vela 12.34;\n" + body, encoding="utf-8")
        stats, after = self.check("python")
        self.assertEqual(after["syntax"], "12.34")
        self.assertNotEqual(after["project_sha256"], before["project_sha256"])
        self.assertEqual(stats["macro_hits"], 1)

    def test_audio_and_visual_edits_are_independent(self):
        self.write(
            "src/main.vela",
            "import {bell} from bells;import {play} from music;svg{bell();play();}",
        )
        music = """const gain=.1;
            export macro play(){
                const tone=s=>gain;
                !sound 3ms $tone;
                !sound 3ms $tone begin=.01;
            }"""
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                self.write("src/music.vela", music)
                self.write("src/bells.vela", "export macro bell(){circle 2 2 1;}")
                self.check(backend)
                svg, wav = self.products()
                self.write("src/bells.vela", "export macro bell(){circle 2 2 2;}")
                stats, report = self.check(backend)
                self.assertEqual(stats["pcm_hits"], 2)
                self.assertEqual(report["audio"]["cache_hits"], 0)
                self.assertNotEqual(svg, self.products()[0])
                self.assertEqual(wav, self.products()[1])
                self.write("src/music.vela", music.replace(".1", ".2"))
                stats, _ = self.check(backend)
                self.assertEqual(stats["macro_hits"], 1)
                self.assertNotEqual(wav, self.products()[1])

    def test_initializer_captures_and_equal_downstream_values(self):
        self.write("src/main.vela", "import {path} from art; svg{path();}")
        self.write(
            "src/art.vela",
            "import {scale} from config;"
            "const [x,y]=[scale(),2];"
            "const n=x+y,points=Array.from({length:3},(_,i)=>[i,n]);"
            "export macro path(){polyline $points;}",
        )
        for backend in BACKENDS:
            with self.subTest(backend=backend):

                def config(v):
                    self.write(
                        "src/config.vela",
                        f"const v={v};export function scale(){{return Math.floor(v/10);}}",
                    )

                config(10)
                self.check(backend)
                old = self.products()
                stats, _ = self.check(backend)
                self.assertEqual(stats["module_const_hits"], 2)
                config(11)
                stats, _ = self.check(backend)
                self.assertEqual(self.products(), old)
                self.assertEqual(stats["module_const_hits"], 1)
                self.assertEqual(stats["macro_hits"], 1)
                config(21)
                stats, _ = self.check(backend)
                self.assertNotEqual(self.products(), old)
                self.assertEqual(stats.get("module_const_hits", 0), 0)
                self.assertEqual(stats.get("macro_hits", 0), 0)

    def test_shared_objects_and_effects_reexecute(self):
        self.write(
            "src/main.vela",
            "import {a,b} from left;import {c} from right;"
            'svg same=$(String(a===b && b===c)) order=$(c.join("-"));',
        )
        self.write("src/data.vela", "export const shared=[];")
        self.write(
            "src/left.vela",
            "import {shared} from data;"
            "const push=shared.push(1);export const a=shared,b=[shared][0];",
        )
        self.write(
            "src/right.vela",
            'import {shared} from "./data.vela";const push=shared.push(2);export const c=shared;',
        )
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                self.check(backend)
                stats, _ = self.check(backend)
                self.assertEqual(stats["module_const_hits"], 1)
                self.assertIn(b'same="true" order="1-2"', self.products()[0])

    def test_nested_macro_boundaries_and_sound(self):
        self.write("src/main.vela", "import {scene} from stage; svg{scene();}")
        self.write(
            "src/stage.vela",
            "import {a} from first; import {b} from second;"
            "export macro scene(){a();b();!sound 2ms $(s=>.2);g{circle 2 2 2;}}",
        )
        self.write("src/second.vela", "export macro b(){rect 1 2 5 6;}")
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                self.write("src/first.vela", "export macro a(){circle 0 0 1;}")
                self.check(backend)
                self.write(
                    "src/first.vela", "// moved\nexport macro a(){circle 0 0 3;}"
                )
                stats, _ = self.check(backend)
                self.assertEqual(stats["macro_hits"], 1)
                self.assertEqual(stats["visual_hits"], 1)
                self.assertEqual(stats["pcm_hits"], 1)

    def test_projection_retargets_source_after_import_change(self):
        self.write(
            "src/main.vela", 'import {scene} from stage;svg "0 0 100 100"{scene();}'
        )
        stage = "import {wire} from first;export macro scene(){!space3d {wire();}}"
        wire = "export macro wire(){line -1 1 0 1 1 0;}"
        self.write("src/first.vela", wire)
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                self.write("src/stage.vela", stage)
                self.write("src/second.vela", "// moved\n" + wire)
                self.check(backend)
                self.write("src/stage.vela", stage.replace("first", "second"))
                stats, moved = self.check(backend)
                self.assertEqual(stats["projection_hits"], 1)
                self.assertEqual(Path(moved["origins"][-1]["file"]).name, "second.vela")
                self.write("src/second.vela", wire.replace("-1", "-2"))
                stats, _ = self.check(backend)
                self.assertEqual(stats.get("projection_hits", 0), 0)

    def test_failed_relink_preserves_previous_build(self):
        self.write("src/main.vela", "import {dot} from lib;svg{dot();}")
        lib = "export macro dot(){circle 0 0 1;}"
        self.write("src/lib.vela", lib)
        self.build()
        old = self.products()
        self.build("--no-imports", error="E_IMPORT_DISABLED")
        Path("src/lib.vela").unlink()
        self.build(error="E_IMPORT_NOT_FOUND")
        self.write("src/lib.vela", "import {entry} from main;" + lib)
        self.build(error="E_IMPORT_CYCLE")
        self.write("src/lib.vela", "export macro dot(){")
        failure = self.build(error="E_PARSE")
        self.assertEqual(Path(failure["file"]).name, "lib.vela")
        self.write("src/lib.vela", "export const missing=1;")
        self.build(error="E_EXPORT")
        self.assertEqual(self.products(), old)
        self.write("src/lib.vela", lib)
        self.assertEqual(self.build()["macro_hits"], 1)

    def test_cached_function_cannot_bypass_initialization_rules(self):
        src = HEADER + "import {draw} from lib; const x=draw();svg x=$x;"
        files = {"lib.vela": HEADER + "export function draw(){return Math.random();}"}
        options = {"modules": files, "seed": 2, "backend": "python"}
        first = IncrementalCompiler(src, "cache", **options)
        first.compile()
        first.store.commit()
        files["lib.vela"] += "const bad=draw();"
        for vm in (
            Compiler(src, **options),
            IncrementalCompiler(src, "cache", **options),
        ):
            with self.assertRaises(VelaError, msg=type(vm).__name__) as failure:
                vm.compile()
            self.assertEqual(failure.exception.code, "E_MODULE")
