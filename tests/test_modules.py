"""Compilation units, isolated module resolution, and shared visual/audio state."""

import json
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import (
    Compiler,
    FileModules,
    Limits,
    VelaError,
    compile_media,
    compile_svg,
    format_source,
    optimize,
)
from vela.__main__ import main
from vela.preview import SourceMap

from .examples import EXAMPLES

HEADER = "vela! 0.5;\n"
BACKENDS = ("rust",)
USE = HEADER + 'import { draw } from "./lib.vela";\n'
MAIN = USE + "svg! { draw(); }"
LIB = HEADER + "export macro draw(){ circle! 8 8 4 fill=red; }"


class ModuleTests(unittest.TestCase):
    def failure(self, code, source, modules=None, **options):
        with self.assertRaises(VelaError) as cm:
            compile_svg(source, modules=modules, **options)
        error = cm.exception
        self.assertEqual(error.code, code, str(error))
        return error

    def test_bare_name_is_static_and_relative_to_importer(self):
        entry = HEADER + 'import {color} from "./lib/palette.vela";svg! fill=$color;'
        palette = (
            HEADER
            + 'import {ink as color1} from colors;const colors="../colors.vela";'
            + "export const color=color1;"
        )
        files = {
            "colors.vela": HEADER + 'export const ink="red";',
            "lib/palette.vela": palette,
            "lib/colors.vela": HEADER + 'export const ink="blue";',
        }
        expected = compile_svg(HEADER + "svg! fill=blue;")
        self.assertEqual(compile_svg(entry, modules=files), expected)
        del files["lib/colors.vela"]
        err = self.failure("E_IMPORT_NOT_FOUND", entry, files)
        self.assertEqual(err.file, "lib/palette.vela")
        self.assertEqual(err.offset, palette.index("colors;"))
        self.assertIn("lib/colors.vela", str(err))

    def test_bare_name_preserved_by_formatting(self):
        for name in ("music", "音色", "notes_2", "from", "as"):
            src = HEADER + f"import {{draw}} from /* local */ {name};svg!{{draw();}}"
            files = {f"{name}.vela": LIB}
            for compact in (False, True):
                with self.subTest(name=name, compact=compact):
                    formatted = format_source(src, compact=compact)
                    self.assertIn(f"from {name};", formatted)
                    self.assertEqual(
                        format_source(formatted, compact=compact), formatted
                    )
                    self.assertEqual(
                        compile_svg(formatted, modules=files),
                        compile_svg(MAIN, modules={"lib.vela": LIB}),
                    )

    def test_bare_name_rejects_paths_and_expressions(self):
        for spec in (
            "./lib",
            "lib.vela",
            "lib/tone",
            "my-lib",
            "if",
            "42",
            "lib()",
            "(lib)",
        ):
            with self.subTest(spec=spec):
                self.failure("E_IMPORT", MAIN.replace('"./lib.vela"', spec))
        self.failure("E_IMPORT_PATH", MAIN.replace("./lib.vela", "lib"), {})
        self.assertIn(
            b"circle",
            compile_svg(
                MAIN.replace("lib.vela", "my-lib.vela"), modules={"my-lib.vela": LIB}
            ),
        )

    def test_names_aliases_closures_and_format(self):
        source = (
            HEADER
            + """
        import { glow as dot, point, paint as color, } from './lights.vela';
        const radius=12, ink="red", from=1, as=2;
        svg! {
          dot(point(from));
          circle! 30 20 $radius fill=$color;
        }"""
        )
        module = (
            HEADER
            + """
        const ink="gold";
        export const [radius,paint]=[3,ink];
        export function point(i){return 8*i;}
        export macro glow(x,r=radius) {
          circle! $x 20 $r fill=$ink opacity=1;
        }"""
        )
        expected = compile_svg(
            HEADER
            + """
            svg! {
              circle! 8 20 3 fill=gold opacity=1;
              circle! 30 20 12 fill=gold;
            }"""
        )
        for backend in BACKENDS:
            for compact in (True, False):
                entry = format_source(source, compact=compact)
                files = {"lights.vela": format_source(module, compact=compact)}
                with self.subTest(backend=backend, compact=compact):
                    self.assertEqual(
                        compile_svg(entry, modules=files, backend=backend), expected
                    )
                    self.assertEqual(format_source(entry, compact=compact), entry)
        with patch("vela.tools.token_count.tokenizer", return_value=(len, {})):
            result = optimize(source, modules={"lights.vela": module})
            self.assertIn("import", result)
            self.assertEqual(
                compile_svg(result, modules={"lights.vela": module}), expected
            )

    def test_diamond_one_initialization_and_no_cross_compile_state(self):
        src = (
            HEADER
            + """
        import {a} from "./a.vela";
        import {b} from "./sub/b.vela";
        svg! count=$(String(a===b)) { characters! $(a.join("-")); }"""
        )
        files = {
            "project/state.vela": HEADER + "export const list=[];",
            "project/a.vela": HEADER
            + """
                import { list } from "./state.vela";
                const init=list.push("a"); export const a=list;""",
            "project/sub/b.vela": HEADER
            + """
                import { list } from ".././state.vela";
                const init=list.push("b"); export const b=list;""",
        }
        hashes = []
        for backend in BACKENDS:
            for _ in range(2):
                steps = []
                vm = Compiler(
                    src,
                    filename="project/main.vela",
                    modules=files,
                    backend=backend,
                    on_step=lambda event, doc, log=steps: log.append(event),
                )
                svg = vm.compile()
                self.assertIn(b'count="true">a-b</svg>', svg)
                self.assertEqual(
                    [e["name"] for e in steps if e["kind"] == "module"],
                    ["project/state.vela", "project/a.vela", "project/sub/b.vela"],
                )
                manifest = vm.manifest(svg)
                self.assertEqual(manifest["budget_used"]["modules"], 3)
                self.assertEqual(manifest["budget_used"]["module_depth"], 2)
                self.assertEqual(len(manifest["sources"]), 4)
                hashes.append(manifest["project_sha256"])
        self.assertEqual(len(set(hashes)), 1)
        files["project/state.vela"] += " // change"
        changed = compile_media(src, filename="project/main.vela", modules=files)
        self.assertNotEqual(changed.manifest["project_sha256"], hashes[0])
        self.assertEqual(changed.manifest["source_sha256"], manifest["source_sha256"])

    def test_library_rules(self):
        self.assertEqual(Compiler(LIB).check(), b"")
        self.failure("E_MODULE", LIB)
        self.failure("E_MODULE", MAIN, {"lib.vela": LIB + "svg!;"})
        self.failure("E_MODULE", MAIN, {"lib.vela": LIB + "seed! 1;"})
        err = self.failure("E_VERSION", MAIN, {"lib.vela": "vela! invalid; macro draw(){}"})
        self.assertEqual((err.file, err.offset), ("lib.vela", len("vela! ")))
        for snippet in ("let x=1;", "default 1;", "svg!;", "class A{}"):
            self.failure("E_EXPORT", HEADER + "export " + snippet)
        for snippet in (
            'import "./a.vela";',
            'import * from "./a.vela";',
            "import {a} from ;",
            "import {a} from `./file.vela`;",
            'const a=1;import {b} from "./b.vela";',
            'svg!{import {a} from "./a.vela";}',
            "macro m(){export const x=3;}",
        ):
            self.failure("E_IMPORT", HEADER + snippet)
        self.assertIn(b"<import-x", compile_svg(HEADER + 'svg!{"import-x"!; "export"!;}'))

    def test_link_errors_precede_execution(self):
        events = []
        files = {"lib.vela": LIB + "const trap=missing;"}
        self.failure(
            "E_EXPORT",
            USE.replace("draw", "absent") + "svg!;",
            files,
            on_step=lambda event, doc: events.append(event),
        )
        self.assertFalse(events)
        for duplicate in (
            "const draw=1;",
            "function draw(){}",
            "macro draw(){}",
            'import { draw } from "./lib.vela";',
        ):
            self.failure("E_NAME", USE + duplicate + "svg!;", files)
        self.failure("E_IMPORT_DISABLED", MAIN)
        self.failure("E_IMPORT_NOT_FOUND", MAIN, {})
        self.failure(
            "E_IMPORT_CYCLE", USE.replace("lib.vela", "main.vela") + "svg!;", {}
        )
        err = self.failure(
            "E_IMPORT_CYCLE",
            MAIN,
            {
                "lib.vela": HEADER + 'import {z} from "./z.vela";export macro draw(){}',
                "z.vela": HEADER + "import {draw} from lib;export const z=1;",
            },
        )
        self.assertEqual(err.file, "z.vela")
        self.assertEqual(
            [p["file"] for p in err.diagnostic()["imports"]], ["main.vela", "lib.vela"]
        )

    def test_bindings_and_initialization_guard(self):
        for backend in BACKENDS:
            files = {"lib.vela": LIB + " const privateName=4;"}
            self.failure("E_TYPE", USE + "draw=1; svg!;", files, backend=backend)
            self.failure(
                "E_MACRO_CONTEXT", USE + "const bad=draw; svg!;", files, backend=backend
            )
            self.failure("E_NAME", USE + "svg! a=$privateName;", files, backend=backend)
            self.failure(
                "E_NAME",
                USE + "const a=1;svg!{draw();}",
                {"lib.vela": HEADER + "export macro draw(){circle! 0 0 $a;}"},
                backend=backend,
            )
            for body in (
                "return Math.random();",
                "seed! 2;return 3;",
                "return getCTM();",
            ):
                module = LIB + "function f(){" + body + "}const x=f();"
                self.failure("E_MODULE", MAIN, {"lib.vela": module}, backend=backend)
            # The implicit camera API no longer exists. Its former call
            # fails as an ordinary missing function. Pure project is legal.
            removed = LIB + "function f(){return camera.project([1,2,3]);}const x=f();"
            self.failure("E_TYPE", MAIN, {"lib.vela": removed}, backend=backend)
            pure = HEADER + 'import {project} from "std:3d";' + LIB[len(HEADER):]
            pure += "const p=project({fx:100,fy:100,cx:50,cy:50},[1,2,3]);"
            self.assertEqual(compile_svg(MAIN, modules={"lib.vela": pure}, backend=backend),
                             compile_svg(MAIN, modules={"lib.vela": LIB}, backend=backend))
            module = (
                HEADER + "export macro draw(){ seed! 3;circle! 1 1 $(Math.random()); }"
            )
            self.assertEqual(
                compile_svg(MAIN, modules={"lib.vela": module}, backend=backend),
                compile_svg(HEADER + "svg!{ seed! 3;circle! 1 1 $(Math.random()); }"),
            )

    def test_nested_diagnostics_and_origins(self):
        entry = HEADER + 'import {draw} from "./lib.vela";\nsvg! { draw(); }'
        lib = HEADER + 'import {part} from "./part.vela";\nexport macro draw(){part();}'
        part = HEADER + "export macro part(){\r\n  circle! 3 5 $unknown;\r\n}"
        for backend in BACKENDS:
            files = {"lib.vela": lib, "part.vela": part}
            err = self.failure("E_NAME", entry, files, backend=backend)
            self.assertEqual(err.offset, part.index("unknown"))
            d = err.diagnostic(entry, "main.vela")
            self.assertEqual(
                (d["file"], d["line"], d["snippet"]),
                ("part.vela", 3, "  circle! 3 5 $unknown;"),
            )
            self.assertEqual([c["file"] for c in d["calls"]], ["main.vela", "lib.vela"])
            self.assertEqual(d["node"]["file"], "part.vela")
            files["part.vela"] = part.replace("$unknown", "2")
            media = compile_media(entry, modules=files, backend=backend)
            origin = media.manifest["origins"][1]
            self.assertEqual(
                (origin["file"], origin["line"], origin["column"]), ("part.vela", 3, 3)
            )
            self.assertEqual(
                [a["file"] for a in origin["calls"]], ["main.vela", "lib.vela"]
            )
            files["part.vela"] = part.replace(";", "", 1)
            self.assertEqual(self.failure("E_PARSE", entry, files).file, "part.vela")

    def test_namespace_references_and_projection(self):
        module = (
            HEADER
            + """
            export macro draw(){
              emit! $({kind:"rect",x:-1,y:-1,z:1,width:2,height:2,fill:"#bf6610"});
              emit! $({kind:"line",x1:-1.5,y1:0,z1:0,x2:1.5,y2:0,z2:0,stroke:"black"});
            }
            export macro paint(){circle! 4 4 2 fill="url(#g)";}
        """
        )
        body = """svg! "0 0 100 100" {
            g! xmlns="urn:custom" { paint(); }
            defs! {radialGradient! id=g {stop! 0 white;}}
            d.scene! camera=$({mode:"ortho",fx:20,fy:20}) { draw(); }
        }"""
        projection = 'import * as d from "std:3d";'
        src = HEADER + projection + 'import {draw,paint} from "./lib.vela";' + body
        for backend in BACKENDS:
            opts = {"strict_refs": True, "strict_svg": True, "backend": backend}
            vm = Compiler(src, modules={"lib.vela": module}, **opts)
            svg = vm.compile()
            self.assertEqual(
                svg, compile_svg(module.replace(HEADER, HEADER + projection).replace("export ", "") + body, **opts)
            )
            self.assertIn(b"M20 50L30 50M70 50L80 50", svg)
            self.assertEqual(SourceMap(vm).summary(2)["file"], "lib.vela")
            bad = module.replace("#g", "#lost")
            warning = self.failure("E_REFERENCE", src, {"lib.vela": bad}, **opts)
            self.assertEqual(warning.file, "lib.vela")

    def test_sound_reuse_and_steps(self):
        lib = (
            HEADER
            + """
            import {pcm} from "std:audio";
            export function bell(f){return s=>.1*Math.sin(f*s);}
            export macro play(t,tr){sound! $(pcm(5ms,bell(440))) track=$tr begin=$t;}
        """
        )
        src = (
            HEADER
            + """import {play} from "./lib.vela";
            svg! { play(0,1); play(.01,2); }"""
        )
        for backend in BACKENDS:
            for level in (0, 1, 2):
                steps = []
                vm = Compiler(
                    src,
                    modules={"lib.vela": lib},
                    backend=backend,
                    optimization=level,
                    on_step=lambda event, doc, log=steps: log.append(event),
                )
                result = vm.manifest(vm.compile())
                a, b = vm.audio_events
                self.assertEqual(a.pcm, b.pcm)
                self.assertEqual([a.start, b.start, a.track, b.track], [0, 480, 1, 2])
                self.assertEqual(result["audio"]["events"][0]["file"], "lib.vela")
                self.assertEqual(
                    result["audio"]["events"][1]["calls"][0]["file"], "main.vela"
                )
                self.assertEqual(result["audio"]["cache_hits"], 1)
                self.assertEqual(
                    [e["file"] for e in steps if e["kind"] == "sound"], ["lib.vela"] * 2
                )

    def test_mdct_decode_once(self):
        from vela.incremental import IncrementalCompiler

        lib = HEADER + 'import {mdct} from "std:audio";'
        lib += "export const voice=mdct([[16000,512,9],[1,-16,[[0,[27,9]]]]]);"
        src = HEADER + 'import {voice} from lib;import {voice as v} from "./lib.vela";'
        # Unequal lengths preclude replaying the first event's PCM. A single
        # spectral frame should be decoded once for both imported aliases.
        with TemporaryDirectory() as directory:
            vm = IncrementalCompiler(
                src + 'import {pcm} from "std:audio";svg!{sound! $(pcm(10ms,voice));sound! $(pcm(11ms,v)) begin=.02;}' ,
                directory, modules={"lib.vela": lib},
            )
            vm.compile()
            self.assertEqual(vm.store.stats["mdct_stores"], 1)
            self.assertEqual(vm.store.stats["mdct_hits"], 0)
            first, second = vm.audio_events
            self.assertTrue(any(first.pcm))
            self.assertEqual(first.pcm, second.pcm[:len(first.pcm)])
            silent = IncrementalCompiler(src + "svg!;", directory, modules={"lib.vela": lib})
            silent.compile()
            self.assertIsNone(silent.audio)
            self.assertEqual(silent.store.stats["mdct_stores"], 0)

    def test_shared_budgets_and_deep_graph(self):
        files = {
            "lib.vela": HEADER
            + 'import {r} from "./r.vela";export macro draw(){circle! 0 0 $r;}',
            "r.vela": HEADER + "export const r=2;",
        }
        size = sum(len(s.encode()) for s in [*files.values(), MAIN])
        for field, limit in (
            ("modules", 1),
            ("module_depth", 1),
            ("source_bytes", size - 1),
        ):
            err = self.failure("E_BUDGET", MAIN, files, limits=Limits(**{field: limit}))
            self.assertEqual(err.details["budget"]["metric"], field)
        result = compile_media(
            MAIN,
            modules=files,
            limits=Limits(modules=2, module_depth=2, source_bytes=size),
        )
        self.assertEqual(result.manifest["budget_used"]["source_bytes"], size)
        nested = (
            HEADER + "export macro draw(){" + "g!{" * 1200 + "circle! 0 0 1;" + "}" * 1201
        )
        self.assertEqual(
            compile_svg(MAIN, modules={"lib.vela": nested}).count(b"<g>"), 1200
        )

    def test_virtual_paths_are_confined(self):
        for spec in (
            "../a.vela",
            "/a.vela",
            "file:///a.vela",
            "https://host/a.vela",
            "C:/a.vela",
            "lib.vela",
            "./lib.js",
            "./dir/../../x.vela",
            "./x:y.vela",
        ):
            with self.subTest(path=spec):
                self.failure("E_IMPORT_PATH", MAIN.replace("./lib.vela", spec), {})

    def test_chimes_example_loads_score_once(self):
        demo = EXAMPLES / "modules"
        src = (demo / "main.vela").read_text(encoding="utf-8")
        files = {
            p.name: p.read_text(encoding="utf-8")
            for p in demo.glob("*.vela")
            if p.name != "main.vela"
        }
        # Keep the real note table, shorten only the waveform tails for CI.
        files["music.vela"] = files["music.vela"].replace("1.75s", "2ms")
        vm = Compiler(src, modules=files, strict_refs=True, strict_svg=True, optimization=1)
        meta = vm.manifest(vm.check())
        self.assertEqual(len(meta["sources"]), 3)
        self.assertEqual(meta["audio"]["event_count"], 10)
        self.assertEqual(meta["audio"]["cache_hits"], 5)
        self.assertTrue(any(vm.audio.pcm))

    def test_longest_path_in_diamond_and_nonrecursive_imports(self):
        files = {
            "a.vela": HEADER + "export const a=1;",
            "b.vela": HEADER + 'import {a} from "./a.vela";export const b=a;',
        }
        src = HEADER + 'import {a} from "./a.vela";import {b} from "./b.vela";svg! x=$b;'
        self.failure("E_BUDGET", src, files, limits=Limits(module_depth=1))
        self.assertIn(
            b'x="1"', compile_svg(src, modules=files, limits=Limits(module_depth=2))
        )
        n = 1100
        chain = {
            f"{i}.vela": HEADER
            + f'import {{x as y}} from "./{i + 1}.vela";export const x=y;'
            for i in range(n)
        }
        chain[f"{n}.vela"] = HEADER + "export const x=7;"
        result = compile_svg(
            HEADER + 'import {x} from "./0.vela";svg! x=$x;',
            modules=chain,
            limits=Limits(modules=n + 1, module_depth=n + 1),
        )
        self.assertIn(b'x="7"', result)


class ModuleCLITests(unittest.TestCase):
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name).resolve()
        self.src = self.root / "entry"
        self.src.mkdir()
        self.file = self.src / "main.vela"
        self.lib = self.src / "lib.vela"
        self.out = self.root / "out.svg"
        self.file.write_bytes(MAIN.encode())
        self.lib.write_text(LIB, encoding="utf-8")

    def cli(self, command, *args, exit_code=0, src=None):
        stdout, stderr = StringIO(), StringIO()
        options = [command, str(src or self.file), *map(str, args), "--json-errors"]
        with redirect_stdout(stdout), redirect_stderr(stderr):
            result = main(options)
        self.assertEqual(result, exit_code, stderr.getvalue())
        return stdout.getvalue(), stderr.getvalue()

    def test_cli_build_check_steps_and_source_hash(self):
        self.cli("check", src=self.lib)
        self.cli("check")
        manifest = self.root / "build.json"
        self.cli("export", "-o", self.out, "--manifest", manifest)
        self.assertIn(b"circle", self.out.read_bytes())
        a = json.loads(manifest.read_bytes())
        self.assertEqual([s["path"] for s in a["sources"]], ["main.vela", "lib.vela"])
        self.assertEqual(a["origins"][1]["file"], str(self.lib))
        output, _ = self.cli("check", "--steps")
        steps = [json.loads(line) for line in output.splitlines()]
        self.assertEqual(
            next(e["file"] for e in steps if e["kind"] == "module"), str(self.lib)
        )
        self.assertEqual(steps[-1]["file"], str(self.file))
        self.assertEqual(steps[-1]["offset"], len(MAIN))
        self.cli("check", "--no-imports", exit_code=1)
        self.cli("check", "--max-modules", 0, exit_code=1)
        self.cli("export", "--format", "svg", "-o", self.lib, exit_code=1)
        self.assertEqual(self.lib.read_text(encoding="utf-8"), LIB)
        self.lib.write_text(LIB.replace("fill=red", "fill=$bad"), encoding="utf-8")
        _, error = self.cli("export", "-o", self.out, exit_code=1)
        d = json.loads(error)
        self.assertEqual(d["file"], str(self.lib))
        self.assertEqual(d["calls"][0]["file"], str(self.file))
        self.assertEqual(d["imports"][0]["file"], str(self.file))
        self.assertIn(b"circle", self.out.read_bytes())

    def test_bare_name_and_explicit_path_share_one_file(self):
        src = (
            HEADER + 'import {draw} from lib;import {draw as other} from "./lib.vela";'
        )
        self.file.write_text(src + "svg!{draw();other();}", encoding="utf-8")
        self.cli("export", "--max-modules", 1, "-o", self.out)
        self.assertEqual(self.out.read_bytes().count(b"<circle"), 2)
        _, err = self.cli("check", "--no-imports", exit_code=1)
        self.assertEqual(json.loads(err)["code"], "E_IMPORT_DISABLED")
        _, err = self.cli("export", "--format", "svg", "-o", self.lib, exit_code=1)
        self.assertEqual(json.loads(err)["code"], "E_IMPORT_PATH")
        self.assertEqual(self.lib.read_text(encoding="utf-8"), LIB)

    def test_paths_and_stdin(self):
        import io

        with patch("sys.stdin", io.TextIOWrapper(io.BytesIO(MAIN.encode()))):
            _, err = self.cli("check", src="-", exit_code=1)
            self.assertEqual(json.loads(err)["code"], "E_IMPORT_DISABLED")
        with patch("sys.stdin", io.TextIOWrapper(io.BytesIO(MAIN.encode()))):
            self.cli("check", "--module-root", self.src, src="-")
        self.lib.rename(self.root / "lib.vela")
        self.file.write_text(MAIN.replace("./lib", "../lib"), encoding="utf-8")
        _, err = self.cli("export", "-o", self.out, exit_code=1)
        self.assertEqual(json.loads(err)["code"], "E_IMPORT_PATH")
        self.assertFalse(self.out.exists())
        self.cli("export", "-o", self.out, "--module-root", self.root)
        self.assertIn(b"circle", self.out.read_bytes())
        self.cli("fmt", "-o", self.root / "new.vela")
        self.assertIn(
            "../lib.vela", (self.root / "new.vela").read_text(encoding="utf-8")
        )

    def test_absolute_in_memory_entry_under_project_root(self):
        entry = self.src / "unsaved.vela"
        modules = FileModules(entry, root=self.root)
        self.assertIn(b"circle", compile_svg(MAIN, modules=modules))
        self.assertFalse(entry.exists())
        with self.assertRaises(VelaError) as error:
            compile_svg(MAIN, modules=FileModules(self.root / "outside.vela", root=self.src))
        self.assertEqual(error.exception.code, "E_IMPORT_PATH")

    def test_symlink_cannot_escape(self):
        target = self.root / "lib.vela"
        self.lib.rename(target)
        try:
            self.lib.symlink_to(target)
        except OSError:
            self.skipTest("symlinks unavailable")
        _, err = self.cli("check", exit_code=1)
        self.assertEqual(json.loads(err)["code"], "E_IMPORT_PATH")

    def test_audio_and_export(self):
        wav = self.root / "piece.wav"
        report = self.root / "report.json"
        self.lib.write_text(
            HEADER + 'import {pcm} from "std:audio";export macro draw(){sound! $(pcm(1ms,s=>.125));}', encoding="utf-8"
        )
        _, warning = self.cli("export", "-o", self.out)
        self.assertEqual(json.loads(warning)["file"], str(self.lib))
        self.cli("export", "-o", wav, "--manifest", report)
        self.assertTrue(wav.read_bytes().startswith(b"RIFF"))
        self.assertEqual(
            json.loads(report.read_bytes())["audio"]["events"][0]["file"], str(self.lib)
        )

    def test_no_disk_access_via_python_api(self):
        with (
            patch("builtins.open", side_effect=AssertionError("no disk reads")),
            self.assertRaises(VelaError) as cm,
        ):
            compile_svg(MAIN, filename=self.file, backend="rust")
        self.assertEqual(cm.exception.code, "E_IMPORT_DISABLED")
