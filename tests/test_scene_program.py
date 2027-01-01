"""VELA 0.9. The work in these cases never requires a browser."""
import json
import shutil
import wave
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from vela import Compiler, VelaError, compile_media, compile_svg, export_html, export_wav, format_source


SOURCE = """vela! 0.9;
svg! "0 0 64 64" {
    rect! 0 0 64 64 fill=#112233;
}
"""
VIEW = {"viewport": (64, 64), "roi": (8, 8, 16, 16)}


def program(source, **options):
    return Compiler(source, **options).compile(target="program")


class SceneTests(unittest.TestCase):
    def test_vector_projection_is_order_independent_and_keeps_references(self):
        source = """vela! 0.9; svg! "0 0 64 64" {
          title! {|Wheels|}
          defs! { circle! 0 0 2 id=hub; }
          use! "#hub" x=$(time+10) y=12 id=front;
        }"""
        for first in ("png", "svg"):
            rev = program(source)
            rev.evaluate(first, at=1, viewport=(64, 64))
            _, pose = rev.evaluate("inspect", object="front", at=1)
            self.assertEqual(pose["object"]["transform"][4:], [11, 12])
            for t in (1, 2, 1):
                data, _ = rev.evaluate("svg", at=t)
                self.assertEqual(data.count(b"<circle"), 1)
                self.assertIn(b"<title>Wheels</title>", data)
                self.assertIn(b'<use href="#hub"', data)
                self.assertIn(f'x="{t+10}"'.encode(), data)

    def test_overlapping_wav_requests(self):
        scene = program("vela! 0.9; import {pcm} from \"std:audio\"; svg! { sound! $(pcm(2s,s=>s/2)); }")
        a, _ = scene.evaluate("wav", duration=(3072, 48000))
        b, info = scene.evaluate("wav", at=(1024, 48000), duration=(3072, 48000))
        self.assertEqual(a[44+4096:], b[44:44+8192])
        self.assertEqual(info["stats"]["audio_reused_frames"], 2048)
        self.assertEqual(len(a), 44+3072*4)

    def test_world_geometry_without_device_viewport(self):
        source = """vela! 0.9; svg! "0 0 64 64" {
            g! id=bike transform="translate(5 10)" { circle! $(time+2) 4 1 id=hub; }
        }"""
        scene = program(source)
        data, info = scene.evaluate("inspect", at=1, object="bike.hub")
        self.assertEqual(data, b"")
        self.assertEqual(info["object"]["center"], [8, 14])
        _, info = scene.evaluate("verify", at=2, object="bike.hub", expect={"center": [8, 14]})
        self.assertFalse(info["proved"])
        self.assertEqual(info["counterexample"]["actual"], [9, 14])
        with self.assertRaisesRegex(ValueError, "E_INPUT"):
            scene.evaluate("verify", object="bike.hub", expect={})

    def test_observation_inputs_are_isolated_and_project_unused_fields(self):
        source = """vela! 0.9; svg! "0 0 64 64" {
            rect! $(state.player.x + camera.x + time) $(viewport.height/4) 2 2 fill=red;
        }"""
        state = {"player": {"x": 2}}
        revision = program(source, state=state, camera={"x": 1})
        state["player"]["x"] = 20
        vector, _ = revision.evaluate("svg", at=1, viewport=(128, 80))
        self.assertIn(b'x="4"', vector)
        self.assertIn(b'y="20"', vector)
        with self.assertRaisesRegex(ValueError, "full scene"):
            revision.evaluate("svg", **VIEW)

        def observe(x, extra=0, cam=4):
            return revision.evaluate(at=1, viewport=(64, 64),
                state={"player": {"x": x}, "unused": extra}, camera={"x": cam})

        a, _ = observe(0)
        b, info = observe(0, 1)
        self.assertEqual(a, b)
        self.assertEqual(info["stats"]["product_hits"], 1)
        self.assertNotEqual(a, observe(0, 1, 2)[0])
        with ThreadPoolExecutor(max_workers=4) as pool:
            for x, (pixels, _) in enumerate(pool.map(observe, range(16))):
                self.assertEqual(pixels.index(bytes([255, 0, 0, 255])) // 4, 64 * 16 + x + 5)
        self.assertEqual(a, observe(0)[0])

    def test_audio_uses_absolute_clock_and_declared_clip(self):
        source = """vela! 0.9; import {pcm} from \"std:audio\"; duration! 100ms;
          svg! "0 0 64 64" {circle! $time 2 1; sound! $(pcm(100ms,t=>.5*time));}"""
        media = compile_media(source)
        self.assertEqual(media.timing.end, .1)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "cut.wav"
            export_wav(media, path, start=.05)
            with wave.open(str(path), "rb") as clip:
                self.assertEqual(clip.getnframes(), 2400)
                first = int.from_bytes(clip.readframes(1)[:2], "little", signed=True)
                self.assertAlmostEqual(first / 32768, .025, places=4)
            export_html(media, Path(folder) / "clip.html")

    @unittest.skipUnless(shutil.which("ffmpeg"), "Requires ffmpeg")
    def test_movie_samples_expressions_with_and_without_viewport(self):
        source = b"""vela! 0.9; duration! 1s; svg! "0 0 64 32" {
            rect! 0 0 64 32 fill=black; rect! $(48*time*time) 0 8 32 fill=white;
        }"""
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "slide.mp4"
            cli = [sys.executable, "-m", "vela", "export", "-", "-o", str(path), "--fps", "4"]
            for options in ([], ["--viewport", "64,32"]):
                result = subprocess.run(cli + options, input=source, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                video = subprocess.check_output(["ffmpeg", "-v", "error", "-i", str(path),
                                                 "-f", "rawvideo", "-pix_fmt", "gray", "-"])
                left = [next((x for x, v in enumerate(video[n:n+64]) if v > 128), None)
                        for n in range(1024, len(video), 2048)]
                self.assertEqual(left, [0, 3, 12, 27])

    def test_independent_leases_and_proofs(self):
        root = program(SOURCE)
        old, _ = root.evaluate(**VIEW)
        self.assertEqual(old, bytes([17, 34, 51, 255]) * 256)
        fork = root.revise("// 新版\n" + SOURCE.replace("112233", "335577"))
        new, info = fork.evaluate(**VIEW)
        self.assertEqual(new, bytes([51, 85, 119, 255]) * 256)
        self.assertEqual(info["stats"]["geometry_instances_built"], 0)
        _, info = fork.evaluate("inspect", **VIEW)
        self.assertEqual(info["candidates"][0]["origin"], len("// 新版\n".encode()) + SOURCE.index("rect"))
        self.assertNotIn("tile_draws", info["stats"])
        self.assertEqual(root.evaluate(**VIEW)[0], old)
        _, info = root.evaluate("verify", rgba=[17, 34, 51, 255], **VIEW)
        self.assertTrue(info["proved"])
        _, info = fork.evaluate("verify", rgba=[17, 34, 51, 255], **VIEW)
        self.assertFalse(info["proved"])
        self.assertEqual(info["counterexample"]["at_px"], [8, 8])
        self.assertIn(b"#112233", root.evaluate("svg")[0])
        self.assertIn(b"#112233", compile_svg(SOURCE))
        self.assertGreater(fork.compile_stats["frontend_parsed_bytes"], 0)
        with self.assertRaisesRegex(ValueError, "E_REGION"):
            root.evaluate(viewport=(64, 64), roi=(60, 60, 16, 16))

    def test_independent_threads(self):
        scene = program("""vela! 0.9; params!(x:ℕ[0,31]=0);
            svg! "0 0 64 64" { rect! $x 0 1 64 fill=red; }""")

        def sample(i):
            return scene.evaluate(bindings={"x": i}, viewport=(64, 64))[0]

        with ThreadPoolExecutor(max_workers=8) as pool:
            for i, frame in enumerate(pool.map(sample, range(32))):
                self.assertEqual(frame[i*4:i*4+4], bytes([255, 0, 0, 255]))
                self.assertEqual(sum(frame), 510 * 64)

    def test_one_source_across_consumers(self):
        source = """vela! 0.9; params!(x:ℕ[0,64]=8);
            macro dot(a){circle! $a 16 4 fill=red;}
            svg! "0 0 64 64" { dot(x + time*8); }
            verify! {x <= 64;}"""
        canonical = format_source(source)
        compiler = Compiler(canonical)
        self.assertIn(b'cx="8"', compiler.check())
        revision = compiler.compile(target="program")
        a, _ = revision.evaluate(viewport=(64,64))
        b, _ = revision.evaluate(viewport=(64,64), at=1)
        self.assertNotEqual(a, b)
        self.assertEqual(a, revision.evaluate(viewport=(64,64), at=0)[0])
        with self.assertRaisesRegex(ValueError, "E_(DOMAIN|PARAM)"):
            revision.evaluate(bindings={"x": 65}, viewport=(64,64))

    def test_reject_alternate_grammar(self):
        invalid = "vela! 0.9; scene(16,16){rect(0,0,16,16)}"
        for action in (format_source, compile_svg, program):
            with self.assertRaises((VelaError, ValueError)):
                action(invalid)

    def test_structured_graphics_and_motion(self):
        revision = program("""vela! 0.8;
svg! "0 0 64 64" {
  g! opacity=.5 transform=$([1,0,0,1,48*(time%1),0]) {
    rect! 0 0 16 64 fill=red;
    rect! 0 0 16 64 fill=red;
  }
}""")
        image, _ = revision.evaluate(viewport=[64, 64], at=(1, 2))
        self.assertEqual(image[:4], bytes(4))
        self.assertEqual(image[32*4:33*4], bytes([128, 0, 0, 128]))
        self.assertEqual(revision.evaluate(viewport=[64, 64], at=1.5)[0], image)
        self.assertNotEqual(revision.evaluate(viewport=[64, 64], at=0)[0], image)

    def test_cli_png_failure_does_not_publish(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "pixel.png"
            cli = [sys.executable, "-m", "vela", "export", "-", "-o", str(target), "--roi"]
            ok = subprocess.run(cli + ["8,8,16,16"], input=SOURCE.encode(), capture_output=True)
            self.assertEqual(ok.returncode, 0, ok.stderr)
            expected = program(SOURCE).evaluate("png", **VIEW)[0]
            self.assertEqual(target.read_bytes(), expected)
            self.assertEqual(int.from_bytes(expected[16:20], "big"), 16)
            bad = subprocess.run(cli + ["60,60,16,16", "--json-errors"], input=SOURCE.encode(), capture_output=True)
            self.assertNotEqual(bad.returncode, 0)
            self.assertEqual(json.loads(bad.stderr)["code"], "E_REGION")
            self.assertEqual(target.read_bytes(), expected)

    def test_proof_inputs_are_distinguishable(self):
        root = program("""vela! 0.9; params!(x:ℕ[0,64]=0);
            svg! "0 0 64 64" {rect! $x 0 32 32 fill=red;}""")
        inside, outside = (
            root.evaluate("verify", rgba=[255, 0, 0, 255], bindings={"x": x}, **VIEW)[1]
            for x in (0, 32)
        )
        self.assertTrue(inside["proved"])
        self.assertFalse(outside["proved"])
        self.assertNotEqual(inside["input_sha256"], outside["input_sha256"])

    def test_cli_service_delivers_each_branch_once(self):
        # Open and revise publish synchronously. Drain pending observations at EOF.
        messages = [
            dict(op="open", entry="main.vela", files={"main.vela": SOURCE}),
            dict(op="revise", base="r0", patch=[dict(
                path="main.vela", replace=SOURCE.replace("112233", "335577")
            )]),
        ]
        for i in range(32):
            rgba = [51, 85, 119, 255] if i % 2 else [17, 34, 51, 255]
            query = dict(kind="verify", viewport_px=[64, 64], roi_px=[8, 8, 16, 16], rgba=rgba)
            messages.append(dict(op="evaluate", rev=f"r{i % 2}", query=query))
        messages.extend(dict(op="release", rev=rev) for rev in ("r0", "r1"))
        data = "".join(json.dumps(dict(v=1, id=str(i), **m)) + "\n" for i, m in enumerate(messages))
        run = subprocess.run(
            [sys.executable, "-m", "vela", "serve", "--stdio"],
            input=data, capture_output=True, text=True, check=True, timeout=30,
        )
        replies = sorted(map(json.loads, run.stdout.splitlines()), key=lambda v: int(v["id"]))
        self.assertEqual([int(r["id"]) for r in replies], list(range(len(messages))))
        for req, reply in zip(messages, replies):
            self.assertTrue(reply["ok"], reply)
            if req["op"] == "evaluate":
                self.assertEqual(reply["rev"], req["rev"])
                self.assertEqual(reply["verification"], "proved")
