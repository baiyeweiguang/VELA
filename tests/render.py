"""Pixel comparisons for the reviewed example pairs only. Run with python -m tests.render."""

import hashlib
import json
import os
import shutil
import unittest
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageChops
from playwright.sync_api import sync_playwright

from vela import compile_svg, format_source
from vela.importer import equivalent

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"
# Timeline seconds, click target at the last sample, optional viewport size.
CASES = {
    "01-basics": ([0], None),
    "02-smil": ([0, 0.5, 0.999, 1, 1.001, 2.5, 5.25], "trigger"),
    "03-css": ([0, 0.25, 1.5, 1.999, 2, 2.001, 4], None),
    "04-text-foreign": ([0], None),
    "05-filter": ([0], None),
    "06-script": ([0, 1, 2], "button"),
    "07-ball": ([0, 0.75, 1.5, 2.25, 2.999, 3, 3.001], None),
    # The first blink reaches its minimum at 0.236 of the eight-second loop.
    "08-pelican": ([0, 0.2, 0.5, 1, 1.887, 1.888, 1.889, 4, 7.999, 8, 8.001], None, (1200, 900)),
    # Seek to the exact loop before the nearby frames. Chromium may reuse cloud
    # edge pixels between 4.799 and 4.8 even on the original SVG.
    "08-pelican-import": ([0, 0.4, 0.8, 1.2, 1.439, 1.44, 1.441, 4.8, 4.799, 4.801], None, (960, 720)),
}


class RenderTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        engine = sync_playwright().start()
        cls.addClassCleanup(engine.stop)
        # Partial rasterization can vary antialiasing along a path after a SMIL seek.
        cls.browser = engine.chromium.launch(
            executable_path=shutil.which("chromium"), args=["--disable-partial-raster"]
        )
        cls.addClassCleanup(cls.browser.close)

    def capture(self, svg, times, click, viewport=(420, 240)):
        url = "https://vela.invalid/test.svg"
        width, height = viewport
        page = self.browser.new_page(viewport={"width": width, "height": height}, device_scale_factor=1)
        errors = []
        page.on("pageerror", lambda exc: errors.append(str(exc)))
        page.route(
            "**/*",
            lambda route: (
                route.fulfill(body=svg, content_type="image/svg+xml")
                if route.request.url == url
                else route.abort()
            ),
        )
        frames = {}

        def shot(key):
            # The previous frame may still be in the compositor after a seek.
            page.evaluate("""() => new Promise(resolve =>
                requestAnimationFrame(() => requestAnimationFrame(() => resolve())))""")
            image = Image.open(BytesIO(page.screenshot())).convert("RGB")
            self.assertNotEqual(image.getextrema(), ((255, 255),) * 3)
            frames[key] = image

        try:
            page.goto(url)
            page.evaluate("""async () => {
                document.documentElement.pauseAnimations();
                await document.fonts.ready;
                const animations = document.getAnimations();
                for (const animation of animations) animation.pause();
                await Promise.all(animations.map(a => a.ready));
                // Seek away from load time before sampling the initial frame.
                document.documentElement.setCurrentTime(0.125);
                for (const animation of animations) animation.currentTime = 125;
                await new Promise(resolve => requestAnimationFrame(() => resolve()));
            }""")
            for t in times:
                page.evaluate(
                    """t => {
                    document.documentElement.setCurrentTime(t);
                    for (const animation of document.getAnimations()) animation.currentTime = t * 1000;
                }""",
                    t,
                )
                # Chromium quantizes the single-precision playhead to microseconds.
                self.assertAlmostEqual(
                    page.evaluate("document.documentElement.getCurrentTime()"), t, delta=2e-6
                )
                shot(t)
            if click:
                page.dispatch_event("#" + click, "click")
                shot("click")
                self.assertIsNotNone(
                    ImageChops.difference(frames[times[-1]], frames["click"]).getbbox()
                )
            if len(times) > 1:
                self.assertIsNotNone(ImageChops.difference(frames[0], frames[times[1]]).getbbox())
            self.assertEqual(errors, [])
            return frames
        finally:
            page.close()

    def test_astrolabe(self):
        path = EXAMPLES / "programs" / "astrolabe.vela"
        svg = compile_svg(path.read_text(), strict_refs=True)
        self.assertEqual(svg, path.with_suffix(".svg").read_bytes())
        frames = self.capture(svg, [0, 7, 12, 24], None, (640, 640))
        self.assertIsNone(ImageChops.difference(frames[0], frames[24]).getbbox())
        self.assertIsNotNone(ImageChops.difference(frames[7], frames[12]).getbbox())

    def test_pixels(self):
        sources = {
            path.stem: path
            for folder in (EXAMPLES, EXAMPLES.parent / "benchmarks" / "fixtures")
            for path in folder.glob("*.vela")
        }
        self.assertEqual(set(CASES), set(sources))
        evidence = {"browser": "Chromium " + self.browser.version, "cases": {}}
        for name, schedule in CASES.items():
            with self.subTest(pair=name):
                reference = sources[name].with_suffix(".svg").read_bytes()
                expected = self.capture(reference, *schedule)
                pretty = sources[name].read_bytes().decode()
                optimized = (
                    (EXAMPLES.parent / "benchmarks" / "optimized" / f"{name}.vela")
                    .read_bytes()
                    .decode()
                )
                variants = {
                    "pretty": pretty,
                    "compact": format_source(pretty, True),
                    "optimized": optimized,
                }
                hashes = {}
                captured = {}
                for variant, source in variants.items():
                    svg = compile_svg(source, strict_refs=True)
                    self.assertTrue(equivalent(svg, reference))
                    digest = hashlib.sha256(svg).hexdigest()
                    hashes[variant] = digest
                    if digest not in captured:
                        captured[digest] = self.capture(svg, *schedule)
                    actual = captured[digest]
                    for point in expected:
                        diff = ImageChops.difference(expected[point], actual[point])
                        self.assertIsNone(
                            diff.getbbox(), f"{name} {variant} at {point}, RGB difference bounds"
                        )
                evidence["cases"][name] = {
                    "reference_sha256": hashlib.sha256(reference).hexdigest(),
                    "outputs": hashes,
                    "frames": list(expected),
                    "click": schedule[1],
                    "viewport": schedule[2] if len(schedule) > 2 else [420, 240],
                    "max_rgb_difference": 0,
                }
                # A moving arrow alone cannot verify that the other animations ran.
                if name == "02-smil":
                    self.assertNotEqual(actual[0].getpixel((40, 40)), actual[0.5].getpixel((40, 40)))
                    self.assertNotEqual(actual[0].getpixel((170, 25)), actual[2.5].getpixel((170, 25)))
                    self.assertNotEqual(actual[0].getpixel((30, 170)), actual[0.5].getpixel((30, 170)))
                    self.assertEqual(actual["click"].getpixel((322, 85)), (168, 85, 247))
                elif name == "06-script":
                    self.assertEqual(actual["click"].getpixel((120, 65)), (8, 174, 148))
                elif name == "08-pelican":
                    self.assertEqual(actual[0].size, (1200, 900))
                    self.assertIsNone(ImageChops.difference(actual[0], actual[8]).getbbox())
                    # Track the foot, front wheel reflector and blink independently.
                    for point, color, at in [
                        ((513, 590), (255, 172, 43), 0.2),
                        ((935, 604), (255, 202, 55), 0.2),
                        ((653, 116), (19, 47, 69), 1.888),
                    ]:
                        self.assertEqual(actual[0].getpixel(point), color)
                        self.assertNotEqual(actual[at].getpixel(point), color)
                elif name == "08-pelican-import":
                    self.assertEqual(actual[0].size, (960, 720))
                    self.assertIsNone(ImageChops.difference(actual[0], actual[4.8]).getbbox())
                    # Track the webbed foot and amber reflector, independent of the scenery.
                    for point, color in [((462, 568), (255, 192, 68)), ((593, 579), (255, 184, 63))]:
                        self.assertNotEqual(actual[0].getpixel(point), actual[0.4].getpixel(point))
                        self.assertIn(color, [actual[t].getpixel(point) for t in (0, 0.4)])
                print(
                    f"{name}: {len(expected)} identical frames, {len(captured)} distinct compilations"
                )
        if os.getenv("VELA_RENDER_EVIDENCE") and len(evidence["cases"]) == len(CASES):
            Path(os.environ["VELA_RENDER_EVIDENCE"]).write_text(json.dumps(evidence, indent=2) + "\n")


if __name__ == "__main__":
    unittest.main()
