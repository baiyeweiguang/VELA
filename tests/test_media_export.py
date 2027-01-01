"""Asset and offline playback tests use the public compilation result."""

import hashlib
import importlib.util
import json
import os
import shutil
import struct
import unittest
import wave
from dataclasses import asdict, replace
from pathlib import Path
from tempfile import TemporaryDirectory
from time import monotonic
from unittest.mock import patch

from vela import (
    AudioOptions,
    Limits,
    VelaError,
    VisualTiming,
    compile_media,
    export_assets,
    export_html,
    export_wav,
)


def compile_scene(content="", **options):
    return compile_media('vela! 0.9;import {pcm} from "std:audio";svg! "0 0 200 100" {' + content + '}', **options)


def external_scene(content, timing=VisualTiming("unknown")):
    """Exercise the player directly with SVG that the VELA emitter never creates."""
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">{content}</svg>'
    return replace(compile_scene(), svg=svg.encode(), timing=timing)


def samples(path):
    with wave.open(str(path)) as wav:
        assert wav.getnchannels() == wav.getsampwidth() == 2
        return list(struct.iter_unpack("<hh", wav.readframes(wav.getnframes())))


class ExportTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def test_assets_preserve_the_whole_mix_and_do_not_pad_to_visual_end(self):
        media = compile_scene("""
            rect! $(keyframes(time,[[0,0],[1,10]])) 0 10 10;
            sound! $(pcm(1ms,(s,n)=>n===0?[1,-1]:[.5,-.5],2)) begin=1ms;
        """)
        report = export_assets(media, self.folder / "out" / "a.b")
        self.assertEqual(report.audio_frames, 96)
        self.assertEqual(report.duration, 1)
        self.assertEqual(set(report.files), {"svg", "wav"})
        self.assertEqual((self.folder / "out" / "a.b.svg").read_bytes(), media.svg)
        frames = samples(self.folder / "out" / "a.b.wav")
        self.assertEqual(frames, [(0, 0)] * 48 + [(32767, -32768)] + [(16384, -16384)] * 47)
        for info in report.files.values():
            data = Path(info["path"]).read_bytes()
            self.assertEqual(info["bytes"], len(data))
            self.assertEqual(info["sha256"], hashlib.sha256(data).hexdigest())
        json.dumps(asdict(report), allow_nan=False)
        html = export_html(media, self.folder / "a.html")
        page = (self.folder / "a.html").read_text(encoding="utf-8")
        self.assertIn('<html lang="en">', page)
        self.assertIn('aria-label="Volume"', page)
        self.assertIn('<button id="play">Play</button>', page)
        self.assertEqual(html.audio_frames, 48000)
        self.assertEqual(html.duration, 1)
        self.assertTrue(html.diagnostics)

    def test_wav_adjacent_cuts_and_padding(self):
        media = compile_scene(
            "const at=5ms;sound! $(pcm(5ms,s=>.5,begin:at)) begin=$at;", audio=AudioOptions(sample_rate=44100),
        )
        self.assertEqual(media.audio.frames, 441)
        for name, t, d, count in (("full", 0, None, 441), ("a", 0, .005, 221),
                                  ("b", .005, .005, 220), ("c", .01, .01, 441)):
            with self.subTest(name=name):
                report = export_wav(media, self.folder / name, start=t, duration=d)
                self.assertEqual(report.sample_rate, 44100)
                self.assertEqual(report.audio_frames, count)
                self.assertEqual(report.duration, count / 44100)
        combined = [pair for name in "abc" for pair in samples(self.folder / name)]
        self.assertEqual(combined, samples(self.folder / "full") + [(0, 0)] * 441)
        self.assertEqual(combined[221], (16384, 16384))
        self.assertEqual(combined[440], (16384, 16384))
        self.assertEqual(combined[441], (0, 0))

    def test_decimal_cuts_share_the_same_half_frame_boundary(self):
        media = compile_scene(
            "sound! $(pcm(100ms,(s,n)=>n/5000));", audio=AudioOptions(sample_rate=44100),
        )
        expected = self.folder / "all.wav"
        export_wav(media, expected)
        combined = []
        for start, duration in ((0, .004), (.004, .051), (.055, .045)):
            wav = self.folder / "part.wav"
            export_wav(media, wav, start=start, duration=duration)
            combined.extend(samples(wav))
        self.assertEqual(len(combined), 4410)
        self.assertEqual(combined, samples(expected))

    def test_indefinite_end_and_syncbase_are_seekable(self):
        scene = external_scene("""
            <rect width="5" height="5">
              <animate attributeName="x" id="a" values="0;1" dur="1s" end="indefinite"/>
              <animate attributeName="y" begin="a.end+1s" values="0;1" dur="1s"/>
            </rect>
        """)
        report = export_html(scene, self.folder / "sync.html", duration=3)
        self.assertEqual(report.duration, 3)

    def test_silent_work_and_unbounded_visual(self):
        silent = compile_scene(audio=AudioOptions(sample_rate=44100))
        self.assertEqual(set(export_assets(silent, self.folder / "still").files), {"svg"})
        self.assertEqual(export_html(silent, self.folder / "still.html").duration, 0)
        with self.assertRaises(VelaError):
            export_wav(silent, self.folder / "still.wav")
        self.assertFalse((self.folder / "still.wav").exists())
        out = export_wav(silent, self.folder / "still.wav", duration=.01)
        self.assertEqual(out.sample_rate, 44100)
        self.assertEqual(samples(self.folder / "still.wav"), [(0, 0)] * 441)
        with self.assertRaises(VelaError) as caught:
            compile_scene("circle! 1 1 $(1+time);")
        self.assertEqual(caught.exception.code, "E_EXPORT_UNSUPPORTED")
        scene = external_scene(
            '<circle cx="1" cy="1" r="1"><animate attributeName="r" values="1;2" '
            'dur="1s" repeatCount="indefinite"/></circle>',
            VisualTiming("indefinite"),
        )
        self.assertIsNone(export_assets(scene, self.folder / "mov").duration)
        with self.assertRaises(VelaError) as caught:
            export_html(scene, self.folder / "mov.html")
        self.assertEqual(caught.exception.code, "E_EXPORT_TIME")
        report = export_html(scene, self.folder / "mov.html", start=2, duration=1.5)
        self.assertEqual((report.start, report.duration, report.audio_frames), (2, 1.5, 0))

    def test_invalid_windows_and_budgets_keep_the_previous_file(self):
        media = compile_scene("sound! $(pcm(1ms,s=>0));", limits=Limits(export_bytes=256, audio_frames=1000))
        path = self.folder / "old"
        path.write_bytes(b"keep")
        for start, duration in ((-1, 1), (0, -1), (0, 0), (0, 1e-10), (0, float("inf")),
                                (float("nan"), 1), (1, None), (1e308, 1)):
            with self.subTest(start=start, duration=duration), self.assertRaises(VelaError) as caught:
                export_wav(media, path, start=start, duration=duration)
            self.assertEqual(caught.exception.code, "E_EXPORT_TIME")
        for fn, duration in ((export_wav, .01), (export_wav, 100000), (export_html, .001)):
            with self.assertRaises(VelaError) as caught:
                fn(media, path, duration=duration)
            self.assertEqual(caught.exception.code, "E_BUDGET")
            budget = caught.exception.details["budget"]
            self.assertGreater(budget["used"], budget["limit"])
            self.assertEqual(budget["option"], "--max-" + budget["metric"].replace("_", "-"))
        self.assertEqual(path.read_bytes(), b"keep")

    def test_multi_file_staging_and_partial_rename_report(self):
        scene = compile_scene("sound! $(pcm(1ms,s=>0));")
        svg, wav = self.folder / "out.svg", self.folder / "out.wav"
        svg.write_bytes(b"old")
        wav.mkdir()
        with self.assertRaises(VelaError) as caught:
            export_assets(scene, self.folder / "out")
        self.assertEqual(caught.exception.code, "E_EXPORT_IO")
        self.assertEqual(svg.read_bytes(), b"old")
        self.assertEqual(caught.exception.details["written"], {})
        wav.rmdir()
        wav.write_bytes(b"old wav")
        replace = os.replace

        def fail_second(src, dest):
            if dest == wav:
                raise PermissionError("test")
            replace(src, dest)

        with patch("vela.media.export.os.replace", side_effect=fail_second), self.assertRaises(VelaError) as caught:
            export_assets(scene, self.folder / "out")
        self.assertEqual(set(caught.exception.details["written"]), {"svg"})
        self.assertEqual(wav.read_bytes(), b"old wav")
        self.assertEqual(set(self.folder.iterdir()), {svg, wav})

    def test_playback_capability_errors_preserve_asset_access(self):
        for content in (
            'script! { characters! "ignored()"; }',
            'rect! onload="ignored()";',
            'image! href="https://example.invalid/art.png";',
            'style! { characters! "@import url(https://example.invalid/x.css);"; }',
            'rect! fill="url(https://example.invalid/p.svg#x)";',
            'foreignObject! 0 0 1 1;',
            '<rect><animate attributeName="x" values="1;2" dur="1s" begin="click"/></rect>',
            '<rect><set attributeName="href" to="file:///x"/></rect>',
            '<rect><animateColor attributeName="fill" begin="click" dur="1s" values="red;blue"/></rect>',
        ):
            with self.subTest(content=content):
                media = external_scene(content) if content.startswith("<") else compile_scene(content)
                out = self.folder / "a.html"
                with self.assertRaises(VelaError) as caught:
                    export_html(media, out, duration=1)
                self.assertEqual(caught.exception.code, "E_EXPORT_UNSUPPORTED")
                self.assertFalse(out.exists())
                export_assets(media, self.folder / "a")
                self.assertEqual((self.folder / "a.svg").read_bytes(), media.svg)


CHROMIUM = shutil.which("chromium") or shutil.which("chromium-browser")


@unittest.skipUnless(CHROMIUM and importlib.util.find_spec("playwright"), "optional Chromium player")
class PlaybackTests(unittest.TestCase):
    def wait(self, page, expression):
        # No unsafe-eval in the offline document's CSP.
        deadline = monotonic() + 5
        while monotonic() < deadline:
            if page.evaluate(expression):
                return
            page.wait_for_timeout(20)
        self.fail(expression)

    def test_offline_player(self):
        from playwright.sync_api import sync_playwright

        media = compile_scene("""
            style! { characters! "@keyframes fade{from{opacity:0}to{opacity:1}} g{animation:fade 1.5s linear}"; }
            defs! { rect! 0 0 30 20 id=play; }
            g! { use! #play x=$(keyframes(time,[[0,0],[2,100]])); }
            text! 0 20 { cdata! "</script><script>alert(1)</script>"; }
            sound! $(pcm(1ms,(s,n)=>[.25,-.25],2)) begin=1s;
        """)
        with TemporaryDirectory() as folder, sync_playwright() as runner:
            path = Path(folder) / "film.html"
            export_html(media, path, start=.9, duration=1)
            html = path.read_text(encoding="utf-8")
            self.assertNotIn("alert(1)", html)
            browser = runner.chromium.launch(executable_path=CHROMIUM)
            try:
                page = browser.new_page(viewport={"width": 390, "height": 800})
                errors = []
                page.on("request", lambda r: errors.append(r.url))
                page.on("pageerror", lambda e: errors.append(str(e)))
                page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
                page.set_content(html)
                self.assertTrue(page.evaluate("!playing && !ctx && document.body.scrollWidth <= 390"))
                # A finished animation without forwards fill leaves getAnimations().
                opacity = "Number(frame.contentWindow.getComputedStyle(doc.querySelector('g')).opacity)"
                page.locator("#seek").fill("0.8")
                self.assertEqual(page.evaluate(opacity), 1)
                page.locator("#seek").fill("0.1")
                self.assertEqual(page.evaluate("svg.getCurrentTime()"), 1)
                self.assertEqual(page.evaluate("doc.querySelector('use').getBBox().x"), 50)
                self.assertAlmostEqual(page.evaluate(opacity), 1 / 1.5, places=5)
                self.assertAlmostEqual(page.evaluate("doc.getAnimations()[0].currentTime"), 1000)
                page.click("#play")
                self.wait(page, "playing && position>.12")
                page.click("#play")
                self.assertTrue(page.evaluate("!playing && Math.abs(svg.getCurrentTime()-.9-position)<1e-5"))
                self.assertEqual(page.evaluate("[buffer.length, buffer.getChannelData(0)[4799], "
                                               "buffer.getChannelData(0)[4800], buffer.getChannelData(1)[4800], "
                                               "buffer.getChannelData(1)[4848]]"), [48000, 0, .25, -.25, 0])
                page.locator("#volume").fill("0.5")
                self.assertEqual(page.evaluate("gain.gain.value"), .5)
                page.click("#mute")
                page.click("#loop")
                page.locator("#seek").fill("0.9")
                page.click("#play")
                self.wait(page, "playing && node.loop && position<.5 && gain.gain.value===0")
                self.assertAlmostEqual(page.evaluate(f"{opacity} - svg.getCurrentTime()/1.5"), 0, places=5)
                page.click("#loop")
                self.wait(page, "!playing && position===duration")
                page.click("#replay")
                self.wait(page, "playing && position<.5")
                self.assertAlmostEqual(page.evaluate(f"{opacity} - svg.getCurrentTime()/1.5"), 0, places=5)
                self.assertFalse(errors)
            finally:
                browser.close()

    def test_output_clock(self):
        from playwright.sync_api import sync_playwright

        media = compile_scene('sound! $(pcm(5ms,s=>.1));')
        with TemporaryDirectory() as folder, sync_playwright() as runner:
            path = Path(folder) / "clock.html"
            export_html(media, path, duration=1)
            browser = runner.chromium.launch(executable_path=CHROMIUM)
            try:
                page = browser.new_page(offline=True)
                page.set_content(path.read_text(encoding="utf-8"))
                # Freeze both clocks and advance the output independently of scheduling.
                page.evaluate("""() => {
                  window.rendered = 10;
                  window.stamp = {contextTime:9.96, performanceTime:2000};
                  performance.now = () => 2000;
                  Object.defineProperties(AudioContext.prototype, {
                    currentTime: {get: () => rendered},
                    state: {get: () => "running"},
                    baseLatency: {get: () => .01},
                    outputLatency: {get: () => .03},
                    getOutputTimestamp: {writable:true, value: () => stamp}
                  });
                  seek.value = .9;
                  seek.dispatchEvent(new Event("input"));
                  loop.click();
                  play.click();
                }""")
                self.assertAlmostEqual(page.evaluate("position"), .9)
                self.assertAlmostEqual(page.evaluate(
                    "rendered=10.01; stamp={contextTime:0, performanceTime:0}; now()"), .9)
                # The output hasn't reached the new source yet. Don't rewind the seek.
                self.assertAlmostEqual(page.evaluate(
                    "rendered=10.02; stamp={contextTime:9.98, performanceTime:2000}; now()"), .9)
                self.assertAlmostEqual(page.evaluate(
                    "rendered=10.08; stamp={contextTime:10.03, performanceTime:1990}; now()"), .94)
                self.assertAlmostEqual(page.evaluate("rendered=10.16; stamp.contextTime=10.10; now()"), .01)
                # Timestamp jitter must not wrap back to the end of the previous loop.
                self.assertAlmostEqual(page.evaluate("stamp.contextTime=10.08; now()"), .01)
                self.assertAlmostEqual(page.evaluate("ctx.getOutputTimestamp=undefined; now()"), .06)
            finally:
                browser.close()
