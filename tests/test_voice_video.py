"""Project recordings and MP4 delivery through the shared Rust dispatcher."""
import json
import os
import shutil
import subprocess
import sys
import unittest
from contextlib import redirect_stderr
from hashlib import sha256
from importlib.util import find_spec
from io import StringIO
from pathlib import Path
from struct import pack
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler, FileModules, Limits, VelaError
from vela.__main__ import main
from .test_audio import samples

HEADER = '!vela 0.8; import {read as load} from "std:audio";'
SOURCE = HEADER + '''
const v=load("./line.wav");
svg data-rate=$v.sampleRate data-n=$v.frames data-c=$v.channels {
  !sound 3 $v.duration $v;
}'''


def wav(data, rate=48000, channels=1, bits=16, fmt=1):
    def chunk(tag, value):
        return tag + pack("<I", len(value)) + value + bytes(len(value) % 2)
    stride = channels * bits // 8
    spec = pack("<HHIIHH", fmt, channels, rate, rate * stride, stride, bits)
    return chunk(b"RIFF", b"WAVE" + chunk(b"JUNK", b"X") + chunk(b"fmt ", spec) + chunk(b"data", data))


class MediaProject(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.src = self.root / "film.vela"
        self.src.write_text(SOURCE, encoding="utf-8")
        self.line = self.root / "line.wav"
        self.mp4 = self.root / "out.mp4"
        self.report = self.root / "report.json"

    def command(self, *args, error=None):
        with redirect_stderr(StringIO()) as err:
            status = main([*map(str, args), "--json-errors", "--manifest", str(self.report)])
        self.assertEqual(status, int(error is not None), err.getvalue())
        if error:
            self.assertEqual(json.loads(err.getvalue())["code"], error)
        else:
            return json.loads(self.report.read_bytes())


class AudioReadTests(MediaProject):
    def compile(self, source=SOURCE, **opts):
        vm = Compiler(source, modules=FileModules(self.src), **opts)
        svg = vm.compile()
        return svg, samples(vm.audio), vm.manifest(svg)

    def test_audio_and_image_read_are_distinct(self):
        from .test_image import PNG
        self.line.write_bytes(wav(pack("<hh", 16384, -16384)))
        (self.root / "cover.png").write_bytes(PNG)
        src = """!vela 0.8;
            import {read, gain} from "std:audio";
            import {read as picture} from "std:image";
            const readers=[picture, read];
            const line=readers[1]("./line.wav");
            svg {
                image href=$(readers[0]("./cover.png"));
                !sound $line.duration $(gain(line,.5));
            }"""
        svg, audio, report = self.compile(src)
        self.assertIn(b"data:image/png;base64,", svg)
        self.assertEqual(audio, [(.25, .25), (-.25, -.25)])
        self.assertEqual(report["images"][0]["path"], "cover.png")
        self.assertEqual(report["audio_files"][0]["path"], "line.wav")

    def test_removed_module_is_unknown(self):
        with self.assertRaises(VelaError) as caught:
            self.compile(SOURCE.replace("std:audio", "std:voice"))
        self.assertEqual(caught.exception.code, "E_IMPORT_NOT_FOUND")

    def test_resample_metadata_and_relative_paths(self):
        self.line.write_bytes(wav(pack("<hh", 16384, -16384), 24000))
        (self.root / "lib").mkdir()
        (self.root / "lib" / "dub.vela").write_text(
            HEADER + 'export function line(){return load("../line.wav");}', encoding="utf-8")
        src = SOURCE.replace('const v=load("./line.wav");',
                             'import {line} from "./lib/dub.vela";const v=line(), copy=load("./line.wav");')
        svg, audio, report = self.compile(src)
        for field in [b'data-rate="24000"', b'data-n="2"', b'data-c="1"']:
            self.assertIn(field, svg)
        self.assertEqual(audio, [(x, x) for x in (.5, 0, -.5, -.25)])
        self.assertEqual(len(report["audio_files"]), 1)
        self.assertEqual(report["audio_files"][0]["sha256"], sha256(self.line.read_bytes()).hexdigest())

    def test_pcm_formats_and_stereo(self):
        for bits, fmt, data in [(8, 1, bytes([64, 192])), (16, 1, pack("<hh", -16384, 16384)),
                                (24, 1, bytes.fromhex("0000c0000040")),
                                (32, 1, pack("<ii", -2**30, 2**30)), (32, 3, pack("<ff", -.5, .5))]:
            self.line.write_bytes(wav(data, channels=2, bits=bits, fmt=fmt))
            svg, audio, _ = self.compile()
            self.assertEqual(audio, [(-.5, .5)])
            self.assertIn(b'data-c="2"', svg)

    def test_invalid_or_inaccessible_recordings(self):
        for data in [b"", wav(b""), wav(b"x"), wav(b"xx")[:-1], wav(b"xx", rate=0),
                     wav(b"xxxxxx", channels=3), wav(b"xx", fmt=6),
                     wav(pack("<f", float("nan")), bits=32, fmt=3)]:
            self.line.write_bytes(data)
            with self.assertRaises(VelaError) as caught:
                self.compile()
            self.assertEqual(caught.exception.code, "E_AUDIO_FORMAT")
        self.line.write_bytes(wav(bytes(12)))
        with self.assertRaises(VelaError) as caught:
            self.compile(limits=Limits(audio_frames=5))
        self.assertEqual(caught.exception.code, "E_BUDGET")
        self.command("check", self.src, "--no-imports", error="E_AUDIO_DISABLED")
        self.command("export", self.src, "-o", self.line, error="E_AUDIO_PATH")
        self.assertEqual(self.line.read_bytes(), wav(bytes(12)))
        with self.assertRaises(VelaError) as caught:
            self.compile(SOURCE.replace("./line", "../line"))
        self.assertEqual(caught.exception.code, "E_AUDIO_PATH")

    def test_incremental_same_size_change(self):
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        results = []
        for value in (1234, 1234, -1234, 1234):
            self.line.write_bytes(wav(pack("<h", value) * 200))
            report = self.command("build", self.src)
            results.append((report["project_sha256"], report["audio"]["pcm_sha256"]))
        self.assertEqual(results[0], results[1])
        self.assertEqual(results[0], results[3])
        for x, y in zip(results[0], results[2]):
            self.assertNotEqual(x, y)
        self.line.unlink()
        self.command("build", self.src, error="E_AUDIO_PATH")


class MovieTests(MediaProject):
    def test_reject_before_render(self):
        self.mp4.write_bytes(b"old")
        for body, code in [('svg;', 'E_EXPORT_TIME'),
                           ('svg {circle 1 1 1 {animate r values="1;2" dur=1s repeatCount=indefinite;}}',
                            'E_EXPORT_TIME'),
                           ('svg {script {!text "alert(1)";}}', 'E_EXPORT_UNSUPPORTED'),
                           ('svg {image href="https://example.invalid/asset.png";}', 'E_EXPORT_UNSUPPORTED')]:
            self.src.write_text('!vela 0.8;' + body, encoding="utf-8")
            self.command("export", self.src, "-o", self.mp4, error=code)
        self.src.write_text("!vela 0.8;svg;", encoding="utf-8")
        with patch.dict(os.environ, VELA_PYTHON=str(self.root / "missing")):
            self.command("export", self.src, "-o", self.mp4, "--duration", "1", error="E_EXPORT_IO")
        self.assertEqual(self.mp4.read_bytes(), b"old")
        self.assertFalse(self.report.exists())


@unittest.skipUnless(shutil.which("chromium") and find_spec("playwright") and find_spec("imageio_ffmpeg"),
                     "requires Chromium and the video extra")
class VideoRenderTests(MediaProject):
    def test_seek_silent_and_recorded(self):
        import imageio_ffmpeg as ff
        self.line.write_bytes(wav(bytes(9600) + pack("<hh", 0, 12000) * 2400))
        for recording in (True, False):
            src = HEADER + '''svg "0 0 63 49" {
              rect 0 0 63 49 fill=red {animate fill values="red;blue" dur=.2s fill=freeze;}
            '''
            if recording:
                src += '!sound .2s $(load("./line.wav"));'
            self.src.write_text(src + "}", encoding="utf-8")
            with patch.dict(os.environ, VELA_PYTHON=sys.executable):
                report = self.command("export", self.src, "-o", self.mp4, "--start", ".1",
                                      "--duration", ".2", "--fps", "10")["export"]
            self.assertEqual(report["video_frames"], 2)
            self.assertEqual(report["audio_frames"], 9600 if recording else 0)
            self.assertEqual(report["files"]["mp4"]["sha256"], sha256(self.mp4.read_bytes()).hexdigest())
            decode = [ff.get_ffmpeg_exe(), "-loglevel", "error", "-i", str(self.mp4)]
            rgb = subprocess.check_output(decode + ["-an", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
            frame_size = 64 * 50 * 3
            self.assertEqual(len(rgb), frame_size * 2)
            first, last = rgb[:frame_size], rgb[frame_size:]
            self.assertGreater(first[0], 60)
            self.assertGreater(first[2], 60)
            self.assertGreater(last[2], 200)
            self.assertLess(last[0], 30)
            sound = subprocess.run(decode + ["-vn", "-ac", "1", "-f", "s16le", "-"],
                                   capture_output=True)
            self.assertEqual(sound.returncode == 0, recording)
            if recording:
                # The clip starts at the voiced half. The tail must be padded with silence.
                import struct
                pcm = [abs(x) for x, in struct.iter_unpack("<h", sound.stdout)]
                self.assertGreater(max(pcm[1000:3000]), 1000)
                self.assertLess(max(pcm[7000:9000]), 200)
