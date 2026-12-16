"""Visual CLI commands can read a completed project build but never publish one."""

import json
import os
import unittest
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import compile_svg
from vela.__main__ import main

from .test_audio import BACKENDS


class PreviewReuseTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        self.src = Path("scene.vela")
        self.src.write_text("!vela 0.5; svg {g {circle 0 0 2;}}", encoding="utf-8")

    def command(self, name, *options, expected=0):
        with redirect_stderr(StringIO()) as errors:
            status = main([name, str(self.src), *options])
        self.assertEqual(status, expected, errors.getvalue())
        return errors.getvalue()

    def preview(self, name, *options):
        # Inspect the exact SVG sent to Chromium without requiring a browser.
        snapshot = {"nodes": [], "browser_messages": []}
        with patch("vela.preview.inspect_frames", return_value=(b"png", snapshot)) as inspect:
            self.command(name, "-o", "out", "--manifest", "meta.json", *options)
        svg = Path("out").read_bytes() if name == "compile" else inspect.call_args.args[1]
        return svg, json.loads(Path("meta.json").read_bytes())

    def files(self):
        return {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in Path("build").rglob("*") if p.is_file()}

    def test_visual_commands_reuse_only_existing_builds(self):
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                opts = ("--backend", backend)
                self.assertNotIn("incremental", self.preview("render", *opts)[1])
                self.assertFalse(Path("build").exists())
                self.command("build", *opts)
                # A successful build's output may have since been moved.
                svg = Path("build/scene.svg").replace("saved.svg").read_bytes()
                before = self.files()
                for cmd, flags in (
                    ("compile", ()),
                    ("render", ()),
                    ("diff", ("--time", "0", "1", "--report", "d.json")),
                ):
                    actual, meta = self.preview(cmd, *opts, *flags)
                    self.assertEqual(actual, svg)
                    self.assertEqual(meta["incremental"]["visual_hits"], 1)
                self.assertEqual(self.files(), before)
                self.assertEqual(main(["clean"]), 0)

    def test_module_edits_and_failed_previews_leave_build_intact(self):
        self.src.write_text('!vela 0.5; import {dot} from shapes; svg {dot();g {rect;}}', encoding="utf-8")
        shapes = Path("shapes.vela")
        code = "!vela 0.5; export macro dot(){circle 0 0 3;}"
        shapes.write_text(code, encoding="utf-8")
        self.command("build")
        before = self.files()
        shapes.write_text(code.replace("3;", "5;"), encoding="utf-8")
        svg, meta = self.preview("render")
        self.assertIn(b'r="5"', svg)
        self.assertGreater(meta["incremental"]["visual_hits"], 0)
        self.assertFalse(any(k.endswith("_stores") for k in meta["incremental"]))
        shapes.write_text("!vela 0.5;", encoding="utf-8")
        self.command("compile", "-o", "unwritten.svg", expected=1)
        self.assertFalse(Path("unwritten.svg").exists())
        self.assertEqual(self.files(), before)

    def test_visual_only_audio_and_random_stream(self):
        src = "!vela 0.5; svg {g {circle $(Math.random()) 1 2;} !sound 1ms $(s=>.1);}"
        self.src.write_text(src, encoding="utf-8")
        self.command("build", "--seed", "42")
        before = self.files()
        for seed, hits in ((42, 1), (43, 0)):
            svg, meta = self.preview("render", "--seed", str(seed))
            self.assertEqual(svg, compile_svg(src, seed=seed))
            self.assertEqual(meta["audio"]["sample_calls"], 0)
            self.assertEqual(meta["audio"]["skipped_events"], 1)
            self.assertEqual(meta["random_calls"], 1)
            self.assertEqual(meta["incremental"].get("visual_hits", 0), hits)
        self.assertEqual(self.files(), before)

    def test_preview_keeps_waveform_writes_and_rechecks_limits(self):
        self.src.write_text(
            "!vela 0.5; svg {let n=0; !sound 1ms $(s=>{n++;return 0;}); g {circle $n 2 3;}}",
            encoding="utf-8",
        )
        self.command("build")
        before = self.files()
        svg, meta = self.preview("render")
        self.assertIn(b'cx="48"', svg)
        self.assertEqual(meta["audio"]["sample_calls"], 48)
        self.assertEqual(meta["incremental"]["visual_hits"], 1)
        error = self.command("compile", "--max-steps", "4", "--json-errors", "-o", "out", expected=1)
        self.assertEqual(json.loads(error)["code"], "E_BUDGET")
        self.assertEqual(self.files(), before)

    def test_broken_objects_and_metadata_are_misses(self):
        self.command("build", "--release")
        options = ("-O2", "--optimize-2d")
        expected, meta = self.preview("compile", *options)
        self.assertEqual(meta["incremental"]["visual_hits"], 1)
        root = Path("build/scene")
        for obj in (root / "objects").iterdir():
            obj.write_bytes(b"damaged")
        before = self.files()
        actual, meta = self.preview("compile", *options)
        self.assertEqual(actual, expected)
        self.assertGreater(meta["incremental"]["invalid"], 0)
        self.assertEqual(self.files(), before)
        (root / "dep-graph.bin").write_bytes(b"bad index")
        actual, meta = self.preview("compile", *options)
        self.assertEqual(actual, expected)
        self.assertNotIn("incremental", meta)

    def test_symlinked_cache_is_ignored(self):
        self.command("build")
        Path("build").rename("saved")
        try:
            Path("build").symlink_to("saved", target_is_directory=True)
        except OSError as exc:
            self.skipTest(str(exc))
        actual, meta = self.preview("compile")
        self.assertEqual(actual, Path("saved/scene.svg").read_bytes())
        self.assertNotIn("incremental", meta)
