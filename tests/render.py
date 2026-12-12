"""Pixel comparisons for the reviewed example pairs only. Run with python -m tests.render."""
from io import BytesIO
from pathlib import Path
import shutil
import unittest

from PIL import Image, ImageChops
from playwright.sync_api import sync_playwright

from vela import compile_svg

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"
# Timeline seconds, click target at the last sample, optional viewport size.
CASES = {
    "01-basics": ([0], None),
    "02-smil": ([0, .5, 2.5, 5.25], "trigger"),
    "03-css": ([0, .25, 1.5, 4], None),
    "04-text-foreign": ([0], None),
    "05-filter": ([0], None),
    "06-script": ([0, 1, 2], "button"),
    "07-ball": ([0, .75, 1.5, 2.25], None),
    "08-pelican": ([0, .4, .8, 1.2, 1.44, 4.8], None, (960, 720)),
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
        page.route("**/*", lambda route: route.fulfill(body=svg, content_type="image/svg+xml")
                   if route.request.url == url else route.abort())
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
                page.evaluate("""t => {
                    document.documentElement.setCurrentTime(t);
                    for (const animation of document.getAnimations()) animation.currentTime = t * 1000;
                }""", t)
                # SVG exposes the playhead as a single-precision float.
                self.assertAlmostEqual(page.evaluate("document.documentElement.getCurrentTime()"), t, delta=1e-6)
                shot(t)
            if click:
                page.dispatch_event("#" + click, "click")
                shot("click")
                self.assertIsNotNone(ImageChops.difference(frames[times[-1]], frames["click"]).getbbox())
            if len(times) > 1:
                self.assertIsNotNone(ImageChops.difference(frames[0], frames[times[1]]).getbbox())
            self.assertEqual(errors, [])
            return frames
        finally:
            page.close()

    def test_pixels(self):
        self.assertEqual(set(CASES), {p.stem for p in EXAMPLES.glob("*.vela")})
        for name, schedule in CASES.items():
            with self.subTest(pair=name):
                expected = self.capture((EXAMPLES / f"{name}.svg").read_bytes(), *schedule)
                actual = self.capture(compile_svg((EXAMPLES / f"{name}.vela").read_text()), *schedule)
                for point in expected:
                    diff = ImageChops.difference(expected[point], actual[point])
                    self.assertIsNone(diff.getbbox(), f"{name} at {point}, RGB difference bounds")
                # A moving arrow alone cannot verify that the other animations ran.
                if name == "02-smil":
                    self.assertNotEqual(actual[0].getpixel((40, 40)), actual[.5].getpixel((40, 40)))
                    self.assertNotEqual(actual[0].getpixel((170, 25)), actual[2.5].getpixel((170, 25)))
                    self.assertNotEqual(actual[0].getpixel((30, 170)), actual[.5].getpixel((30, 170)))
                    self.assertEqual(actual["click"].getpixel((322, 85)), (168, 85, 247))
                elif name == "06-script":
                    self.assertEqual(actual["click"].getpixel((120, 65)), (8, 174, 148))
                elif name == "08-pelican":
                    self.assertEqual(actual[0].size, (960, 720))
                    self.assertIsNone(ImageChops.difference(actual[0], actual[4.8]).getbbox())
                    # Track the webbed foot and amber reflector, independent of the scenery.
                    for point, color in [((462, 568), (255, 192, 68)), ((593, 579), (255, 184, 63))]:
                        self.assertNotEqual(actual[0].getpixel(point), actual[.4].getpixel(point))
                        self.assertIn(color, [actual[t].getpixel(point) for t in (0, .4)])
                print(f"{name}: {len(expected)} identical frames")


if __name__ == "__main__":
    unittest.main()
