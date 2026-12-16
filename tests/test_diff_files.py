"""Command-level checks for finished SVG and WAV comparisons."""

import json
import unittest
import wave
from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO, TextIOWrapper
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import preview
from vela.__main__ import arguments, main

from .test_preview import AVAILABLE


def art(body):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 30">{body}</svg>'


class PairCase(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.left, self.right = self.root / "a.svg", self.root / "b.SVG"
        self.left.write_text(art(""), encoding="utf-8")
        self.right.write_bytes(self.left.read_bytes())
        self.args = ["diff", str(self.left), "--against", str(self.right), "--time"]

    def run_pair(self, *args, status=0):
        with (TextIOWrapper(BytesIO(), encoding="utf-8") as stream,
              redirect_stdout(stream), redirect_stderr(StringIO()) as errors):
            code = main(self.args + list(map(str, args)))
            self.assertEqual(code, status, errors.getvalue())
            stream.flush()
            return stream.buffer.getvalue(), errors.getvalue()


class PairValidation(PairCase):
    def test_reject_conflicts_and_incompatible_modes(self):
        for extra in (
            ["0", "--report", str(self.left)],
            ["0", "--report", str(self.right.with_suffix(".wav"))],
            ["0", "-o", str(self.left.with_suffix(".wav"))],
            ["0", "-o", "frames", "--report", "frames/000000-left.png"],
            ["0", "-o", "frames", "--report", "frames"],
            ["0", "--manifest", "map.json"],
            ["0", "--probe", "8"],
            ["0", "-o", "-"],
            ["0", "1", "-o", "pair.png"],
        ):
            with self.subTest(extra=extra), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                arguments(self.args + extra)
        for files in (["a.vela", "--against", "b.svg"], ["a.svg", "--against", "b.png"], ["a.svg"]):
            with self.subTest(files=files), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                arguments(["diff", *files, "--time", "0"])

    def test_invalid_before_launch(self):
        with patch("vela.preview._playback", side_effect=AssertionError("unexpected browser")):
            for args in (["nan"], ["-1"], ["0", "inf"], ["0", "--width", "9000"],
                         ["0", "--threshold", "256"], ["0", "--region", "0", "0", "70", "1"],
                         ["0", "--max-nodes", "0"], ["0", "--max-source-bytes", "3"]):
                with self.subTest(args=args):
                    out, errors = self.run_pair(*args, "--json-errors", status=1)
                    self.assertFalse(out)
                    self.assertIn(json.loads(errors)["code"], ("E_RENDER", "E_BUDGET"))
            for data in (b"<x", b"<html/>", art("").replace("60 30", "30 30").encode(),
                         ('<!DOCTYPE svg [<!ENTITY a "x">]>' + art("&a;")).encode("utf-16")):
                with self.subTest(data=data):
                    self.right.write_bytes(data)
                    out, errors = self.run_pair("0", "--json-errors", status=1)
                    self.assertFalse(out)
                    self.assertEqual(json.loads(errors)["code"], "E_RENDER")

    def test_failed_batch_keeps_old_frames_and_report(self):
        first, report = self.root / "000000-left.png", self.root / "report.json"
        first.write_bytes(b"saved")
        report.write_bytes(b"prior")

        def fail(*args, save, **kwargs):
            save(0, b"left", b"right", b"diff")
            raise ValueError("second sample failed")

        before = set(self.root.iterdir())
        with patch("vela.tools.diff.compare_frames", side_effect=fail):
            for budget in (10, 4096):
                out, err = self.run_pair(0, 1, "--max-export-bytes", budget, "-o", self.root,
                                         "--report", report, "--json-errors", status=1)
                self.assertEqual(json.loads(err)["code"], "E_BUDGET" if budget == 10 else "E_RENDER")
                self.assertFalse(out)
                self.assertEqual(first.read_bytes(), b"saved")
                self.assertEqual(report.read_bytes(), b"prior")
                self.assertEqual(set(self.root.iterdir()), before)


@unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
class PairPlayback(PairCase):
    def test_synchronized_seeks_reuse_two_pages_and_save_pngs(self):
        from PIL import Image

        body = """<g id="meter"><rect x="6" width="10" height="5" fill="red">
          <animate attributeName="opacity" begin="1s" dur="2s"
            values="1;0;1" keyTimes="0;.25;1"/>
        </rect></g>"""
        self.left.write_text(art(body), encoding="utf-8")
        self.right.write_text(art("<title>New</title>" + body.replace("1;0;1", "1;1;1")), encoding="utf-8")
        for path in (self.left, self.right):
            with wave.open(str(path.with_suffix(".wav")), "wb") as wav:
                wav.setparams((2, 2, 48000, 32, "NONE", ""))
                wav.writeframes(bytes(128))

        report = self.root / "report.json"
        with patch("vela.preview._open_page", wraps=preview._open_page) as opened:
            out, err = self.run_pair(1.5, 1, 1.5, "-o", self.root / "frames", "--report", report)
        self.assertFalse(out or err)
        self.assertEqual(opened.call_count, 2)
        self.assertIs(opened.call_args_list[0].args[0], opened.call_args_list[1].args[0])
        data = json.loads(report.read_bytes())
        self.assertTrue(data["audio"]["equal"])
        self.assertFalse(data["svg"]["bytes_equal"])
        change = data["svg"]["changes"][0]
        self.assertEqual(change["object_id"], "meter")
        self.assertEqual(change["animation"]["before"]["key_times"], [1, 1.5, 3])
        v = data["visual"]
        self.assertFalse(v["samples_equal"])
        self.assertFalse(v["scripts"] or v["external_resources"] or v["browser_messages"])
        self.assertEqual(v["changed_frames"], 2)
        frames = v["frames"]
        self.assertEqual([f["actual_times"] for f in frames], [[1.5, 1.5], [1, 1], [1.5, 1.5]])
        self.assertEqual([f["changed_pixels"] for f in frames], [50, 0, 50])
        self.assertEqual(frames[0]["bbox"], [6, 0, 16, 5])
        self.assertEqual(len(list((self.root / "frames").glob("*.png"))), 9)
        for key, path in frames[0]["files"].items():
            self.assertEqual(Path(path).name, f"000000-{key}.png")
            with Image.open(path) as image:
                self.assertEqual(image.size, (60, 30))
                self.assertEqual(image.format, "PNG")

    def test_css_scripts_threshold_and_independent_audio(self):
        body = """<style>@keyframes slide { to {transform: translateX(20px)} }
              rect {animation: slide 2s linear infinite}</style>
            <rect width="10" height="5" fill="red"/>"""
        self.left.write_text(art(body), encoding="utf-8")
        self.right.write_text(art(body + "<script>document.documentElement.remove()</script>"), encoding="utf-8")
        self.left.with_suffix(".wav").write_bytes(b"broken")
        out, err = self.run_pair(0, 1)
        self.assertFalse(err)
        data = json.loads(out)
        self.assertTrue(data["visual"]["samples_equal"])
        self.assertFalse(data["svg"]["bytes_equal"])
        self.assertEqual(data["audio"]["status"], "error")
        self.assertIsNone(data["audio"]["equal"])
        self.right.write_text(art(body.replace("red", "#fe0000")), encoding="utf-8")
        image = self.root / "only.png"
        out, _ = self.run_pair(1, "--region", 12, 0, 10, 5, "--threshold", 1, "-o", image)
        sample, = json.loads(out)["visual"]["frames"]
        self.assertEqual(sample["max_delta"], 1)
        self.assertIsNone(sample["bbox"])
        self.assertEqual(sample["files"], {"diff": str(image)})
        self.assertTrue(image.is_file())

    def test_audio_change_even_with_identical_svg(self):
        for path, last in ((self.left, 0), (self.right, 1)):
            with wave.open(str(path.with_suffix(".wav")), "wb") as wav:
                wav.setparams((1, 2, 44100, 8, "NONE", ""))
                wav.writeframes(bytes(15) + bytes([last]))
        out, _ = self.run_pair(0, 1, "--width", 120, "--report", "-")
        data = json.loads(out)
        self.assertTrue(data["svg"]["bytes_equal"])
        self.assertTrue(data["visual"]["samples_equal"])
        self.assertEqual(data["visual"]["height"], 60)
        self.assertEqual(data["audio"]["first_different_frame"], 7)
        self.assertFalse(data["audio"]["equal"])
