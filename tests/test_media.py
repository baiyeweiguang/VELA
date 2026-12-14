"""Language version, SVG optimization and public interface contracts for sound."""

import json
import unittest
import wave
from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO, TextIOWrapper
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import (
    AudioBuffer,
    AudioOptions,
    Compiler,
    VelaError,
    VisualTiming,
    compile_media,
    compile_svg,
    format_source,
    optimize,
    parse,
    serialize,
)
from vela.__main__ import main

from .test_space import document, space
from .test_svg_reuse import PORTABLE, TILES
from .test_uvmesh import CARD, UV

SOUND = "!sound 1ms $(s=>.125);"
PROGRAM = f'!vela 0.4; svg "0 0 100 50" {{ {SOUND} }}'


class IntegrationTests(unittest.TestCase):
    def test_language_versions(self):
        for version in ("0.2", "0.3"):
            with self.assertRaises(VelaError) as cm:
                compile_svg(PROGRAM.replace("0.4", version))
            self.assertEqual(cm.exception.code, "E_VERSION")
            src = f"!vela {version}; const noise=42; svg x=$noise;"
            self.assertIn(b'x="42"', compile_svg(src))
            self.assertIsNone(compile_media(src).audio)
        with self.assertRaises(ValueError):
            Compiler(PROGRAM, audio=44100)
        newer = """!vela 0.4; const p=new Path2D("M0 0L3 4");
        svg $([0,0,40,40]) {
            !timeline dur=1s samples=2 {
                g transform=$(t=>matrix([1,0,0,1,t*p.getTotalLength(),0])) {
                    !sound 1ms $((s,n)=>noise(n)*.2);
                }
            }
        }"""
        media = compile_media(newer, audio=AudioOptions(sample_rate=44100))
        self.assertEqual(media.timing, VisualTiming("finite", 1))
        self.assertEqual(media.audio.frames, 44)
        self.assertIn(b'viewBox="0 0 40 40"', media.svg)
        self.assertEqual(media.svg, serialize(parse(newer)))

    def test_sound_in_2d_content_only(self):
        for code in (f"!vela 0.4; {SOUND} svg;", space(SOUND).replace("0.3", "0.4")):
            with self.subTest(code=code), self.assertRaises(VelaError) as cm:
                compile_media(code)
            self.assertEqual(cm.exception.code, "E_AUDIO_CONTEXT")

    def test_3d_texture_instances_and_hidden_panel(self):
        # The plane is behind the camera. UV triangles share a single declaration.
        body = f"""
        !timeline samples=3 dur=1s {{
            !space3d {{
                !camera 0 0 10 0 0 0; !intrinsic 100 100;
                plane 0 0 20 1 1 {{ {SOUND} rect 0 0 1 1; }}
                {CARD}{UV}transform=$(t=>"rotateY("+30*t+")") {{
                    {SOUND} circle .5 .5 .2;
                }}
            }}
        }}
        """
        source = document(body).replace("0.3", "0.4")
        for level in (0, 1, 2):
            with self.subTest(level=level):
                media = compile_media(source, optimization=level, strict_svg=True)
                self.assertEqual(media.manifest["audio"]["event_count"], 2)
                self.assertIn(b"<use", media.svg)
                self.assertEqual(media.manifest["audio"]["peak"], .25)

    def test_svg_reuse_keeps_event_multiplicity(self):
        source = TILES.replace("0.3", "0.4").replace("circle 0 0 4", """
            !sound .05ms $(s=>.001);
            circle 0 0 4""")
        original = compile_media(source)
        optimized = compile_media(source, **PORTABLE)
        self.assertLess(len(optimized.svg), len(original.svg))
        self.assertEqual(optimized.manifest["svg_optimization"]["group_uses"], 80)
        self.assertEqual(optimized.manifest["audio"]["event_count"], 80)
        self.assertEqual(original.audio, optimized.audio)
        self.assertEqual(optimized.svg, compile_svg(TILES, **PORTABLE))

    def test_source_compaction_checks_pcm_too(self):
        with patch("vela.optimizer.tokenizer", return_value=(len, {})):
            compact = optimize(PROGRAM)
            self.assertEqual(compact, format_source(PROGRAM, compact=True))
            self.assertEqual(compile_media(compact).audio, compile_media(PROGRAM).audio)
            for changed in (PROGRAM.replace(".125", ".25"), PROGRAM.replace("!sound ", "!sound 2 ")):
                with (
                    patch("vela.optimizer.format_source", return_value=changed),
                    self.assertRaisesRegex(VelaError, "格式化改变了输出"),
                ):
                    optimize(PROGRAM)

    def test_panel_control_flow_keeps_emitted_sound_within_the_scene(self):
        for jump in ("return", "break", "continue"):
            with self.subTest(jump=jump):
                source = document(f"""
                macro hit() {{
                    for (const i of [0]) {{
                        !space3d {{
                            plane 0 0 0 1 1 {{ {SOUND} {jump}; }}
                        }}
                    }}
                }}
                hit();
                """).replace("0.3", "0.4")
                media = compile_media(source)
                self.assertEqual(media.audio.frames, 48)
                self.assertEqual(media.manifest["audio"]["event_count"], 1)
        failed = document(f"""
            !space3d {{
                plane 0 0 0 1 1 {{ {SOUND} }}
                circle 0 0 0 -1;
            }}
        """).replace("0.3", "0.4")
        vm = Compiler(failed)
        with self.assertRaises(VelaError):
            vm.compile()
        self.assertEqual(vm.audio_events, [])
        self.assertEqual(vm.audio_sample_count, 48)

    def test_event_and_visual_duration_share_the_export_grid(self):
        for unit in ("175ms", ".175s"):
            body = f"""
            !timeline dur={unit} {{
                circle 0 0 1 {{animate cx values="0;1";}}
                !sound {unit} $(s=>0);
            }}"""
            media = compile_media(document(body).replace("0.3", "0.4"),
                                  audio=AudioOptions(44100), optimization=1)
            self.assertEqual(media.timing.end, .175)
            self.assertEqual(media.audio.frames, 7718)
        for rate, channels in [(0, 2), (48000, 1), (44100, 3)]:
            with self.assertRaises(ValueError):
                AudioBuffer(rate, channels, 1, bytes(4 * channels))

    def test_smil_bound(self):
        for attrs, expected in [
            ("dur=500ms begin=.75s repeatCount=3", 2.25),
            ("dur=1s repeatDur=1.5s", 1.5),
            ("dur=1s repeatCount=indefinite end=2s", 2.0),
            ('dur="01:00" begin=-1s', 59.0),
            ('dur="00:01:10" end=1min', 60.0),
            ("dur=1s repeatCount=indefinite", "indefinite"),
            ("dur=2s begin=click", "unknown"),
            ('dur=2s begin="0;5"', "unknown"),
        ]:
            with self.subTest(attrs=attrs):
                code = document(f'circle 0 0 1 {{ animate r values="1;2" {attrs}; }}')
                if isinstance(expected, str):
                    self.assertEqual(compile_media(code).timing, VisualTiming(expected))
                else:
                    self.assertEqual(compile_media(code).timing, VisualTiming("finite", expected))
        self.assertEqual(compile_media(PROGRAM).timing, VisualTiming("static"))
        for body in ('g style="animation: move 1s";', 'style { !text "@keyframes x {}"; }',
                     'script { !text "alert(1)"; }'):
            self.assertEqual(compile_media(document(body)).timing, VisualTiming("unknown"))


class MediaCliTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.src = self.root / "input.vela"
        self.src.write_text(PROGRAM, encoding="utf-8")
        self.manifest = self.root / "manifest.json"

    def run_command(self, name, *options, status=0):
        output, errors = TextIOWrapper(BytesIO(), encoding="utf-8"), StringIO()
        with output, redirect_stdout(output), redirect_stderr(errors):
            code = main([name, str(self.src), "--json-errors", *map(str, options)])
            self.assertEqual(code, status, errors.getvalue())
            output.flush()
            return output.buffer.getvalue(), errors.getvalue()

    def test_svg_warning_check_and_event_log(self):
        dst = self.root / "output.svg"
        _, errors = self.run_command("compile", "-o", dst, "--manifest", self.manifest)
        self.assertEqual(json.loads(errors)["code"], "W_AUDIO_OMITTED")
        self.assertEqual(dst.read_bytes(), compile_svg(PROGRAM))
        report = json.loads(self.manifest.read_text(encoding="utf-8"))
        self.assertEqual(report["output_bytes"], dst.stat().st_size)
        audio = report["audio"]
        self.assertEqual(audio["pcm_bytes"], 0)
        self.assertEqual(audio["sample_calls"], 0)
        self.assertEqual(audio["skipped_events"], 1)
        self.assertIsNone(audio["peak"])
        self.assertIsNone(audio["events"][0]["channels"])
        self.assertEqual(self.run_command("check"), (b"", ""))
        out, _ = self.run_command("steps")
        events = [json.loads(row) for row in out.splitlines()]
        self.assertEqual([r["frames"] for r in events if r["kind"] == "sound"], [48])

    def test_visual_build_does_not_validate_samples_but_check_and_export_do(self):
        self.src.write_text("!vela 0.4; svg { !sound 1ms $(s=>NaN); }", encoding="utf-8")
        _, warning = self.run_command("compile", "-o", self.root / "ok.svg", "--max-audio-samples", 0)
        self.assertEqual(json.loads(warning)["code"], "W_AUDIO_OMITTED")
        for name, times in (("render", ["0"]), ("diff", ["0", ".1"])):
            with patch("vela.preview.inspect_frames", return_value=(b"frame", {"browser_messages": []})):
                self.run_command(name, "-o", self.root / "frame.png", "--time", *times,
                                 "--max-audio-samples", 0, "--manifest", self.manifest)
                info = json.loads(self.manifest.read_text(encoding="utf-8"))["audio"]
                self.assertEqual(info["sample_calls"], 0)
        for argv in (("check",), ("steps",), ("export", "-o", self.root / "bad.wav")):
            _, errors = self.run_command(*argv, status=1)
            self.assertEqual(json.loads(errors)["code"], "E_AUDIO_SAMPLE")

    def test_export_modes_and_manifest(self):
        prefix = self.root / "build/test.name"
        self.run_command("export", "-o", prefix, "--format", "assets", "--sample-rate", 44100)
        self.assertEqual(Path(f"{prefix}.svg").read_bytes(), compile_svg(PROGRAM))
        with wave.open(f"{prefix}.wav") as w:
            self.assertEqual((w.getframerate(), w.getnframes()), (44100, 44))
        for fmt in ("wav", "html"):
            path = self.root / f"clip.{fmt}"
            self.run_command("export", "-o", path, "--start", ".0005", "--duration", ".001",
                             "-O1", "--manifest", self.manifest)
            manifest = json.loads(self.manifest.read_text(encoding="utf-8"))
            self.assertEqual(manifest["timing"]["kind"], "static")
            self.assertEqual(manifest["export"]["audio_frames"], 48)
            self.assertEqual(manifest["export"]["files"][fmt]["bytes"], path.stat().st_size)

    def test_export_selected_tracks(self):
        self.src.write_text("""!vela 0.4; svg {
            !sound $(44/sampleRate) $(s=>.25);
            !sound 1 1ms $(s=>[.5,-.5]);
            !sound 2 1ms $(s=>.25) begin=1ms;
        }""", encoding="utf-8")
        path = self.root / "tracks.wav"
        self.run_command("export", "-o", path, "--sample-rate", 44100, "--track", 1,
                         "--track", 0, "--track", 1, "--manifest", self.manifest)
        with wave.open(str(path)) as wav:
            self.assertEqual(wav.getnframes(), 88)
            self.assertEqual(wav.readframes(88), b"\x00\x60\x00\xe0" * 44 + bytes(44 * 4))
        info = json.loads(self.manifest.read_bytes())["audio"]
        self.assertEqual(info["selected_tracks"], [0, 1])
        for value in ("-1", "256", "2.5", "voice"):
            with self.subTest(value=value), redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                main(["export", str(self.src), "-o", str(path), "--track", value])

    def test_stdout_manifest_counts_utf8_bytes_before_publish(self):
        wav = self.root / "声音.wav"

        def export(destination, limit, status=0):
            return self.run_command("export", "-o", wav, "--duration", ".1", "--manifest", destination,
                                    "--max-export-bytes", limit, status=status)

        # The limit itself appears in the manifest. Keep all three limits five digits long.
        export(self.manifest, 99999)
        total = wav.stat().st_size + self.manifest.stat().st_size
        wav.write_bytes(b"keep")
        out, err = export("-", total - 1, status=1)
        self.assertEqual(out, b"")
        self.assertEqual(wav.read_bytes(), b"keep")
        error = json.loads(err)
        self.assertEqual(error["code"], "E_BUDGET")
        self.assertEqual(error["budget"]["metric"], "export_bytes")
        self.assertEqual(error["budget"]["used"], total)

        out, _ = export("-", total)
        self.assertEqual(wav.stat().st_size + len(out), total)
        self.assertEqual(json.loads(out)["export"], json.loads(self.manifest.read_bytes())["export"])

    def test_errors_preserve_output(self):
        dst = self.root / "output.wav"
        dst.write_bytes(b"keep")
        _, err = self.run_command("export", "-o", dst, "--max-audio-frames", "47", status=1)
        self.assertEqual(json.loads(err)["budget"]["option"], "--max-audio-frames")
        self.src.write_text(PROGRAM.replace(".125", "2"), encoding="utf-8")
        for name, args in (("check", []), ("export", ["-o", dst])):
            _, err = self.run_command(name, *args, status=1)
            self.assertEqual(json.loads(err)["code"], "E_AUDIO_CLIP")
            self.assertEqual(dst.read_bytes(), b"keep")
        self.run_command("export", "-o", dst, "--clip", "hard")
        self.assertTrue(dst.read_bytes().startswith(b"RIFF"))
        self.src.write_text(PROGRAM.replace("1ms", "-1ms"), encoding="utf-8")
        svg = self.root / "output.svg"
        svg.write_bytes(b"keep")
        _, err = self.run_command("compile", "-o", svg, status=1)
        self.assertEqual(json.loads(err)["code"], "E_AUDIO_TIME")
        self.assertEqual(svg.read_bytes(), b"keep")

    def test_asset_path_collision(self):
        prefix = self.root / "output"
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
            main(["export", str(self.src), "-o", str(prefix), "--format", "assets",
                  "--manifest", str(prefix.with_suffix(".wav"))])
        self.assertFalse(prefix.with_suffix(".svg").exists())

    def test_export_stages_manifest_before_replacing_output(self):
        old = self.root / "old.wav"
        old.write_bytes(b"keep")
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
            main(["export", str(self.src), "-o", str(old), "--manifest", str(old / "summary.json")])
        self.manifest.mkdir()
        _, err = self.run_command("export", "-o", old, "--manifest", self.manifest, status=1)
        self.assertEqual(json.loads(err)["written"], {})
        self.assertEqual(old.read_bytes(), b"keep")
