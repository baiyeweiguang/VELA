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
        self.scene.write_bytes(b"!vela 0.5;svg {g {circle 1 2 3;}}")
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
        expected = ["check", "build", "export", "locate", "fmt", "optimize", "import-svg", "clean"]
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

    def test_only_one_stream_can_own_stdout(self):
        for args in (
            ("build", "--manifest", "-"),
            ("build", "scene.vela", "-o", "-", "--manifest", "-"),
            ("check", "--steps", "--manifest", "-"),
        ):
            with self.subTest(args=args), redirect_stderr(StringIO()) as err:
                with self.assertRaises(SystemExit):
                    arguments(list(args))
                self.assertIn("stdout", err.getvalue())

    def test_invalid_targets(self):
        for args in (
            ("build", "--release"),
            ("build", "scene.vela", "-o", "result.svg", "--release"),
            ("build", "scene.vela", "-o", "scene.vela"),
            ("build", "scene.vela", "-o", "file", "--manifest", "file"),
            ("check", "--snapshot-dir", "images"),
        ):
            with self.subTest(args=args), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                arguments(list(args))

    def test_standalone_outputs_never_start_a_project(self):
        for args in ((), ("-",), ("scene.vela", "-o", "-")):
            self.assertEqual(self.command("build", *args), (self.svg, ""))
        report, _ = self.command("build", "-o", "copy.svg", "--manifest", "-")
        self.assertEqual(json.loads(report)["source"], "<stdin>")
        self.assertEqual(Path("copy.svg").read_bytes(), self.svg)
        self.assertFalse(Path("build").exists())
        self.assertFalse(Path("release").exists())

    def test_file_stdout_and_project_outputs_match(self):
        self.scene.write_bytes(b"!vela 0.5;svg {g {circle 1 2 3;} !sound 1ms $(s=>.1);}")
        doc, err = self.command("build", "scene.vela", "--manifest", "-")
        self.assertEqual(err, "")
        self.assertEqual(set(json.loads(doc)["export"]["files"]), {"svg", "wav"})
        self.assertEqual(Path("build/scene.svg").read_bytes(), self.svg)
        self.assertTrue(Path("build/scene.wav").is_file())
        for option, stats in (([], {"visual_hits": 1}), (["--no-cache"], {"disabled": True})):
            with self.subTest(option=option):
                data, err = self.command("build", "scene.vela", "-o", "-", "--stats",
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
        out, err = self.command("build", "-o", str(target), "--manifest", "-",
                                "--max-export-bytes", str(len(self.svg)), "--json-errors", status=1)
        self.assertFalse(out)
        self.assertEqual(json.loads(err)["budget"]["metric"], "export_bytes")
        self.assertEqual(target.read_bytes(), b"keep")
        Path("blocked").mkdir()
        out, err = self.command("build", "-o", str(target), "--manifest", "blocked", status=1)
        self.assertEqual(target.read_bytes(), b"keep")
        self.assertIn("E_EXPORT_IO", err)
        out, err = self.command("build", "-o", "blocked", "--manifest", "-", status=1)
        self.assertFalse(out)

    def test_check_steps_also_accepts_a_library(self):
        self.scene.write_bytes(b"!vela 0.5; export const radius=1;")
        data, err = self.command("check", "scene.vela", "--steps")
        self.assertFalse(err)
        self.assertEqual(json.loads(data.splitlines()[0])["kind"], "syntax")
        self.assertFalse(Path("build").exists())

    def test_explicit_outputs_preserve_project_metadata(self):
        self.command("build", "scene.vela")
        for file in ("build.map.json", "vela-products.json", "dep-graph.bin"):
            target = Path("build/scene", file)
            previous = target.read_bytes()
            self.command("build", "scene.vela", "-o", str(target), status=2)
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
        self.scene.write_text('!vela 0.5;import {read} from "std:image";'
                              'svg { g; image href=$(read("./000001.svg")); }')
        self.command("check", "scene.vela", "--steps", "--snapshot-dir", ".", status=2)
        self.assertEqual(target.read_bytes(), PNG)
