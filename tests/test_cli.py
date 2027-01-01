"""Public commands and the file and pipe modes of the VELA CLI."""

import json
import os
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO, TextIOWrapper
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import compile_svg
from vela.__main__ import arguments, main


class CommandLineTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(temp.name)
        self.scene = Path("scene.vela")
        self.scene.write_bytes(b"vela! 0.5;svg! {g! {circle! 1 2 3;}}")
        self.svg = compile_svg(self.scene.read_text())

    def command(self, *args, status=0):
        with (TextIOWrapper(BytesIO(self.scene.read_bytes()), encoding="utf-8") as src,
              TextIOWrapper(BytesIO(), encoding="utf-8") as out,
              patch("sys.stdin", src), redirect_stdout(out), redirect_stderr(StringIO()) as err):
            self.assertEqual(main(list(args)), status, err.getvalue())
            out.flush()
            return out.buffer.getvalue(), err.getvalue()

    @patch.dict(os.environ, COLUMNS="100")
    def test_public_commands(self):
        expected = ["check", "run", "build", "link", "export", "locate",
                    "fmt", "optimize", "import-svg", "clean", "serve"]
        with redirect_stdout(StringIO()) as out, self.assertRaises(SystemExit) as cm:
            arguments(["--help"])
        self.assertEqual(cm.exception.code, 0)
        commands = [line.split()[0] for line in out.getvalue().splitlines()
                    if line.startswith("    ") and line[4:5].isalpha()]
        self.assertEqual(commands, expected)
        for name in (*expected, "compile", "steps", "bench", "render", "diff"):
            with self.subTest(name=name), redirect_stdout(StringIO()), redirect_stderr(StringIO()):
                with self.assertRaises(SystemExit) as cm:
                    arguments([name, "--help"])
                self.assertEqual(cm.exception.code, 0 if name in expected else 2)

    def test_run_redirected_script_once(self):
        self.scene.write_text(
            'vela! 0.9;import {println} from "std:io";'
            'export function main(args){println(args.join("|"));return 7;}')
        self.assertEqual(self.command("run", "-", "--", "a b", "--help", status=7),
                         (b"a b|--help\n", ""))

    def test_only_one_stream_can_own_stdout(self):
        for args in (
            ("export", "--manifest", "-"),
            ("export", "scene.vela", "-o", "-", "--manifest", "-"),
            ("check", "--steps", "--manifest", "-"),
        ):
            with self.subTest(args=args), redirect_stderr(StringIO()) as err:
                with self.assertRaises(SystemExit):
                    arguments(list(args))
                self.assertIn("stdout", err.getvalue())

    def test_invalid_targets(self):
        for args in (
            ("export", "--release"),
            ("export", "scene.vela", "-o", "result.svg", "--release"),
            ("export", "scene.vela", "-o", "scene.vela"),
            ("export", "scene.vela", "-o", "file", "--manifest", "file"),
            ("check", "--snapshot-dir", "images"),
        ):
            with self.subTest(args=args), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                arguments(list(args))

    def test_program_is_relocatable_and_binds_inputs_on_export(self):
        part = Path("part.vela")
        part.write_text("vela! 0.9;export const offset=3;")
        self.scene.write_text(
            'vela! 0.9; import {offset} from "./part.vela"; params!(x:ℕ[0,30]=4); '
            'duration! 1s; svg! "0 0 32 32" {circle! $(time+offset+x+(state.dx??0)) 4 2;}',
            encoding="utf-8")
        report, err = self.command("build", "scene.vela", "--manifest", "-")
        self.assertEqual(err, "")
        program = Path("build/scene.vprog")
        data = program.read_bytes()
        self.assertEqual(set(json.loads(report)), {"source", "program"})
        self.assertEqual(json.loads(report)["program"]["bytes"], len(data))
        self.assertNotIn(str(Path.cwd()).encode(), data)
        self.assertEqual(self.command("build", "scene.vela", "-o", "-"), (data, ""))
        part.write_text("vela! 0.9;export const offset=23;")
        self.command("check", str(program))
        pose, _ = self.command("export", str(program), "-o", "-", "--start", "1",
                               "--param", "x=7", "--state", '{"dx":1}')
        self.assertIn(b'cx="12"', pose)
        program.write_bytes(data + b"x")
        out, err = self.command("export", str(program), "-o", "-", status=1)
        self.assertFalse(out)
        self.assertIn("E_PROGRAM", err)
        self.command("clean")
        self.assertEqual(program.read_bytes(), data + b"x")

    def test_build_does_not_accept_observation_flags(self):
        for option in (("--state", "{}"), ("--param", "x=1"), ("--seed", "7"), ("-o", "a.svg")):
            with self.subTest(option=option), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                arguments(["build", "scene.vela", *option])

    def test_program_preserves_deep_groups_and_numeric_literals(self):
        self.scene.write_text("vela! 0.9;svg!{" + "g!{"*220 + "circle! $(1e999>0?7:9) 6 1;" + "}"*221)
        self.command("build", "-o", "deep.vprog")
        self.assertEqual(self.command("export", "deep.vprog", "-o", "-"), self.command("export"))
        self.command("build", "scene.vela")
        self.assertTrue(Path("build/scene.vprog").is_file())
        self.command("clean")
        self.assertFalse(Path("build/scene.vprog").exists())
        self.assertTrue(Path("deep.vprog").is_file())

    def test_start_zero_requests_a_pose_even_for_representable_motion(self):
        self.scene.write_text("vela! 0.9;duration! 2s;svg!{circle! $(2+time*3) 6 1;}")
        self.command("build", "-o", "scene.vprog")
        for source in ("scene.vela", "scene.vprog"):
            args = ("export", source, "-o", "-")
            self.assertIn(b'values="2;8"', self.command(*args)[0])
            for t, cx in (("0", b'cx="2"'), ("1", b'cx="5"')):
                pose, _ = self.command(*args, "--start", t)
                self.assertIn(cx, pose)
                self.assertNotIn(b"<animate", pose)
        self.scene.write_text("vela! 0.9;svg!{circle! $(Math.sin(time)) 6 1;}")
        out, err = self.command("export", status=1)
        self.assertFalse(out)
        self.assertIn("E_EXPORT_UNSUPPORTED", err)
        self.assertIn(b'cx="0"', self.command("export", "--start", "0")[0])

    def test_standalone_outputs_never_start_a_project(self):
        for args in ((), ("-",), ("scene.vela", "-o", "-")):
            self.assertEqual(self.command("export", *args), (self.svg, ""))
        report, _ = self.command("export", "-o", "copy.svg", "--manifest", "-")
        self.assertEqual(json.loads(report)["source"], "<stdin>")
        self.assertEqual(Path("copy.svg").read_bytes(), self.svg)
        self.assertFalse(Path("build").exists())
        self.assertFalse(Path("release").exists())

    def test_svg_precision_and_unsupported_writes(self):
        for expr, precision in (("time", "exact"), ("time*time", "sampled")):
            self.scene.write_text(f"vela! 0.9; duration! 1s; svg!{{circle! $({expr}) 5 1;}}")
            self.command("build", "-o", "scene.vprog")
            for src in ("scene.vela", "scene.vprog"):
                for opts, expected in (((), precision), (("--start", "0"), "static")):
                    data, _ = self.command("export", src, "-o", "a.svg", "--manifest", "-", *opts)
                    info = json.loads(data)["export"]
                    self.assertEqual(info["precision"], expected)
                    self.assertEqual("sampled_intervals" in info, expected == "sampled")
                    self.assertEqual(b"<animate" in Path("a.svg").read_bytes(), not opts)
        self.scene.write_text('vela! 0.9; duration! 1s; svg! {text! 0 0 {characters! $time;}}')
        before = Path("a.svg").read_bytes()
        for path in ("a.svg", "new.svg"):
            _, err = self.command("export", "scene.vela", "-o", path, status=1)
            self.assertIn("E_EXPORT_UNSUPPORTED", err)
        self.assertEqual(before, Path("a.svg").read_bytes())
        self.assertFalse(Path("new.svg").exists())

    def test_wav_exports_sample_only_the_selected_absolute_window(self):
        self.scene.write_text(
            "vela! 0.9;import {pcm} from \"std:audio\";svg! { sound! $(pcm(1s,s=>NaN)); "
            "sound! $(pcm(5000s,(s,n)=>n===192000000?.25:0)) begin=1s; }"
        )
        self.command("build", "scene.vela")
        for entry in ("scene.vela", "build/scene.vprog"):
            doc, err = self.command(
                "export", entry, "-o", "clip.wav", "--start", "4001", "--duration", ".001",
                "--max-audio-frames", "48", "--max-audio-samples", "48", "--manifest", "-",
            )
            self.assertEqual(err, "")
            audio = json.loads(doc)["audio"]
            self.assertEqual((audio["first_frame"], audio["sampled_frames"]), (4001 * 48000, 48))
            self.assertEqual(Path("clip.wav").read_bytes()[44:], bytes([0, 32, 0, 32]) + bytes(47 * 4))

    def test_file_stdout_and_project_outputs_match(self):
        self.scene.write_bytes(b"vela! 0.5;import {pcm} from \"std:audio\";svg! {g! {circle! 1 2 3;} sound! $(pcm(1ms,s=>.1));}")
        doc, err = self.command("export", "scene.vela", "--manifest", "-")
        self.assertEqual(err, "")
        self.assertEqual(set(json.loads(doc)["export"]["files"]), {"svg", "wav"})
        self.assertEqual(Path("build/scene.svg").read_bytes(), self.svg)
        self.assertTrue(Path("build/scene.wav").is_file())
        for option, stats in (([], {"visual_hits": 1}), (["--no-cache"], {"disabled": True})):
            with self.subTest(option=option):
                data, err = self.command("export", "scene.vela", "-o", "-", "--stats",
                                         "--json-errors", "--manifest", "file.json", *option)
                self.assertEqual(data, self.svg)
                warning, summary = map(json.loads, err.splitlines())
                self.assertEqual(warning["code"], "W_AUDIO_OMITTED")
                self.assertLessEqual(stats.items(), summary.items())
                info = json.loads(Path("file.json").read_bytes())
                self.assertEqual(info["audio"]["sample_calls"], 0)
                self.assertEqual("incremental" in info, not option)

    def test_budget_and_staging_failures_preserve_previous_output(self):
        target = Path("out.svg")
        target.write_bytes(b"keep")
        out, err = self.command("export", "-o", str(target), "--manifest", "-",
                                "--max-export-bytes", str(len(self.svg)), "--json-errors", status=1)
        self.assertFalse(out)
        self.assertEqual(json.loads(err)["budget"]["metric"], "export_bytes")
        self.assertEqual(target.read_bytes(), b"keep")
        Path("blocked").mkdir()
        out, err = self.command("export", "-o", str(target), "--manifest", "blocked", status=1)
        self.assertEqual(target.read_bytes(), b"keep")
        self.assertIn("E_EXPORT_IO", err)
        out, err = self.command("export", "--format", "svg", "-o", "blocked", "--manifest", "-", status=1)
        self.assertFalse(out)

    def test_check_steps_also_accepts_a_library(self):
        self.scene.write_bytes(b"vela! 0.5; export const radius=1;")
        data, err = self.command("check", "scene.vela", "--steps")
        self.assertFalse(err)
        self.assertEqual(json.loads(data.splitlines()[0])["kind"], "syntax")
        self.assertFalse(Path("build").exists())

    def test_explicit_outputs_preserve_project_metadata(self):
        self.command("export", "scene.vela")
        for file in ("build.map.json", "vela-products.json", "dep-graph.bin"):
            target = Path("build/scene", file)
            previous = target.read_bytes()
            self.command("export", "scene.vela", "--format", "svg", "-o", str(target), status=2)
            self.command("check", "scene.vela", "--manifest", str(target), status=2)
            self.assertEqual(target.read_bytes(), previous)

    def test_snapshot_cannot_replace_a_manifest(self):
        target = Path("000001.svg")
        target.write_bytes(b"keep")
        self.command("check", "scene.vela", "--steps", "--snapshot-dir", ".",
                     "--manifest", str(target), status=2)
        self.assertEqual(target.read_bytes(), b"keep")

    def test_snapshot_does_not_replace_a_raster_before_read(self):
        from .test_image import PNG

        target = Path("000001.svg")
        target.write_bytes(PNG)
        self.scene.write_text('vela! 0.5;import {read} from "std:image";'
                              'svg! { g!; image! href=$(read("./000001.svg")); }')
        self.command("check", "scene.vela", "--steps", "--snapshot-dir", ".", status=2)
        self.assertEqual(target.read_bytes(), PNG)
