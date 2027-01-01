"""Pixel comparisons for the reviewed example pairs only. Run with python -m tests.render."""

import hashlib
import json
import math
import os
import shutil
import unittest
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageChops
from playwright.sync_api import sync_playwright

from vela import compile_media, compile_svg, format_source, optimize
from vela.tools.importer import equivalent
from vela.tools.token_count import asset

from .examples import EXAMPLE_OPTIONS, EXAMPLES, FIXTURES

# Timeline seconds, click target at the last sample, optional viewport size.
IMPORT_CASES = {
    "01-basics": ([0], None),
    "02-smil": ([0, 0.5, 0.999, 1, 1.001, 2.5, 5.25], "trigger"),
    "03-css": ([0, 0.25, 1.5, 1.999, 2, 2.001, 4], None),
    "04-text-foreign": ([0], None),
    "05-filter": ([0], None),
    "06-script": ([0, 1, 2], "button"),
    "07-ball": ([0, 0.75, 1.5, 2.25, 2.999, 3, 3.001], None),
    # Seek to the exact loop before the nearby frames. Chromium may reuse cloud
    # edge pixels between 4.799 and 4.8 even on the original SVG.
    "08-pelican-import": (
        [0, 0.4, 0.8, 1.2, 1.439, 1.44, 1.441, 4.8, 4.799, 4.801],
        None,
        (960, 720),
    ),
}


# Retain the independent reference frames for scenes shared with the import suite.
ORIGINALS = {"smil": "02-smil", "text-foreign": "04-text-foreign", "filter": "05-filter"}
CASES = {
    **IMPORT_CASES,
    **{name: IMPORT_CASES[original] for name, original in ORIGINALS.items()},
    "pelican": ([0, 0.25, 0.625, 1.25, 1.32, 1.45, 5.72, 6.34, 10, 9.999, 10.001], None, (1280, 720)),
    "astrolabe": ([0, 7, 12, 24], None, (640, 640)),
    "beats": ([0, 0.5, 1.2, 2], None, (240, 100)),
    "blink": ([0, 1.45, 1.7, 3.82, 4.8], None, (360, 240)),
    "branches": ([0], None, (400, 300)),
    "curve": ([0, 1, 2, 4], None, (360, 360)),
    "dial": ([0, 1, 2, 4], None, (360, 360)),
    "css": ([0, 1, 2.5, 5], "button", (360, 220)),
    "reflection": ([0], None, (720, 440)),
    "orbit": ([0, 2, 4, 5.5, 7.99, 8], None, (720, 540)),
    "visibility": ([0], None, (460, 356)),
    "viaduct": ([0, 0.4375, 4, 8.75, 9.3625, 13.99, 14], None, (1200, 760)),
    "west-lake": ([0, 1.5, 8.5, 12, 21.5, 24], None, (1200, 800)),
    "summit": ([0, 0.6, 1.6, 3, 4.96, 6.99, 7], None, (960, 540)),
    "crane-lantern": ([0, 1.2, 4.31, 5.2, 6.15, 7.99, 8], None, (960, 640)),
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

    def test_optimized_orbit_and_visibility(self):
        source = """vela! 0.3;
        svg "0 0 100 100" width=100 height=100 {
          rect 0 0 100 100 fill=#e0e0ee;
          !space3d {
            !intrinsic ortho 10 10 50 50;
            !orbit 360 samples=64 dur=4s repeatCount=1;
            rect -1 -2 0 2 4 fill=navy;
            for(let i=0;i<8;i++){
              line -3 $(i*.4-1.4) -1 3 $(i*.4-1.4) -1 stroke=#ffbc11 stroke-width=2;
            }
          }
        }"""
        times = [0, 0.5001, 0.9376, 1.0001, 1.0626, 2.0001, 3.0001, 3.9376, 4.01]
        original = self.capture(compile_svg(source), times, None, (100, 100))
        for level in (1, 2):
            svg = compile_svg(source, optimization=level)
            self.assertIn(b"<style>", svg)
            rendered = self.capture(svg, times, None, (100, 100))
            for t in times:
                diff = ImageChops.difference(original[t], rendered[t]).convert("L")
                # Include antialiased edges, immediately before and after clipping.
                mean = sum(i * n for i, n in enumerate(diff.histogram())) / 10000
                self.assertLess(mean, 0.05 if level == 1 else 1.5, (level, t))

    def test_partial_line_occlusion(self):
        # One segment pierces the surface and continues beyond its edge.
        line = "line! -4 0 -1 4 0 1 stroke=#00b6ac stroke-width=6;"
        face = "rect! -2 -1 0 4 2 fill=#ffac65;"
        for body in (line + face, face + line):
            source = (
                'vela! 0.3; svg! "0 0 100 100" width=100 height=100 {'
                "!space3d { !camera 0 0 10 0 0 0; !intrinsic ortho 10 10 50 50;" + body + "}}"
            )
            image = self.capture(compile_svg(source), [0], None, (100, 100))[0]
            for x in (20, 60, 80):
                self.assertEqual(image.getpixel((x, 50)), (0, 182, 172))
            self.assertEqual(image.getpixel((40, 50)), (255, 172, 101))

    def test_ellipse_and_visible_arcs(self):
        # Evaluate the original world ellipse point by point. An opaque panel
        # through its center hides exactly the half with negative world Z.
        for ortho in (False, True):
            for panel in (False, True):
                lens = "ortho 50 44" if ortho else "500 440"
                screen = "rect! -3.9 -3 0 7.8 6 fill=#162434;" if panel else ""
                program = f"""vela! 0.3;
                    svg! "0 0 440 320" width=440 height=320 {{
                      !space3d {{
                        !intrinsic {lens} 220 160;
                        {screen}
                        ellipse! 0 0 0 2.8 1.8 transform="rotateZ(24) rotateX(46)"
                          fill=none stroke=#ffba61 stroke-width=5;
                      }}
                    }}"""
                svg = compile_svg(program)
                self.assertIn(b"A" if panel else b"<ellipse", svg)
                frame = self.capture(svg, [0], None, (440, 320))[0]
                a, b = math.radians(24), math.radians(46)
                for i in range(180):
                    t = i * math.tau / 180
                    if abs(math.sin(t)) < 0.12:
                        continue
                    x, y = 2.8 * math.cos(t), 1.8 * math.sin(t)
                    z = math.sin(b) * y
                    y *= math.cos(b)
                    k = 1 if ortho else 10 / (10 - z)
                    u = 220 + 50 * k * (x * math.cos(a) - y * math.sin(a))
                    v = 160 - 44 * k * (x * math.sin(a) + y * math.cos(a))
                    color = (22, 36, 52) if panel and z < 0 else (255, 186, 97)
                    self.assertEqual(
                        frame.getpixel((int(u), int(v))), color, (ortho, panel, i)
                    )

    def test_crossing_meshes(self):
        # A ray through each pixel intersects each plane independently in world
        # space. No compiler projection, visibility or clipping math is reused.
        for ortho in (True, False):
            lens = "ortho 84 84" if ortho else "504 504"
            for s in (-2.2, -1, -0.5, 0, 0.5, 1, 2.2):
                program = """vela! 0.3;
                function band(m,d){
                  return [[-2.1,-.76],[2.1,-.76],[2.1,.76],[-2.1,.76]]
                    .map(([x,y])=>[x,y+.28*m*x,-.6*m*x-d]);
                }
                const F=[[0,1,2],[0,2,3]];
                svg "0 0 440 260" width=440 height=260 {
                  !space3d {
                    !camera 0 0 6 0 0 0;
                    !intrinsic LENS 220 130;
                    mesh $(band(1,0)) $F fill=#52d5c6;
                    mesh $(band(-1,OFFSET)) $F fill=#ffac65;
                  }
                }""".replace("LENS", lens).replace("OFFSET", str(1.2 * s))
                with self.subTest(ortho=ortho, s=s):
                    pixels = self.capture(compile_svg(program), [0], None, (440, 260))[0].load()
                    tested = 0
                    for i in range(440):
                        x = (i + 0.5 - 220) / 84
                        if ortho:
                            a, b = 6 + 0.6 * x, 6 - 0.6 * x + 1.2 * s
                            ka = kb = 1
                        else:
                            a, b = 6 / (1 - 0.1 * x), (6 + 1.2 * s) / (1 + 0.1 * x)
                            ka, kb = a / 6, b / 6
                        if abs(x) * max(ka, kb) > 2.1 - 2 / 84 or abs(a - b) < 1.2 * 2 / 84:
                            continue
                        want = (82, 213, 198) if a < b else (255, 172, 101)
                        for j in range(260):
                            y = (130 - j - 0.5) / 84
                            if max(abs(y - 0.28 * x) * ka, abs(y + 0.28 * x) * kb) > 0.76 - 2 / 84:
                                continue
                            self.assertEqual(pixels[i, j], want, (i, j))
                            tested += 1
                    self.assertGreater(tested, 9000)
                    if ortho and s == 0:
                        self.assertEqual(tested, 25592)

    def test_pixels(self):
        sources = {p.stem: p for folder in (EXAMPLES, FIXTURES) for p in folder.glob("*.vela")}
        self.assertEqual(set(CASES), set(sources))
        originals = {}
        evidence = {"browser": "Chromium " + self.browser.version, "cases": {}}
        for name, schedule in CASES.items():
            with self.subTest(pair=name):
                pretty = sources[name].read_bytes().decode()
                reference = sources[name].with_suffix(".svg").read_bytes()
                expected = self.capture(reference, *schedule)
                if name in ORIGINALS:
                    baseline = originals.pop(ORIGINALS[name])
                    for point, frame in expected.items():
                        self.assertIsNone(
                            ImageChops.difference(frame, baseline[point]).getbbox(),
                            f"{name} changed the original image at {point}",
                        )
                elif name in ORIGINALS.values():
                    originals[name] = expected
                variants = {"pretty": pretty, "compact": format_source(pretty, True)}
                if asset("o200k_base").is_file() and (
                    name in IMPORT_CASES or name in ("pelican", "astrolabe", "orbit", "visibility")
                ):
                    variants["optimized"] = optimize(variants["compact"], seed=42)
                hashes = {}
                captured = {}
                for variant, source in variants.items():
                    svg = compile_svg(source, strict_refs=True, **EXAMPLE_OPTIONS.get(name, {}))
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
                if name in ("02-smil", "smil"):
                    self.assertNotEqual(actual[0].getpixel((40, 40)), actual[0.5].getpixel((40, 40)))
                    self.assertNotEqual(actual[0].getpixel((170, 25)), actual[2.5].getpixel((170, 25)))
                    self.assertNotEqual(actual[0].getpixel((30, 170)), actual[0.5].getpixel((30, 170)))
                    self.assertEqual(actual["click"].getpixel((322, 85)), (168, 85, 247))
                elif name == "06-script":
                    self.assertEqual(actual["click"].getpixel((120, 65)), (8, 174, 148))
                elif name == "css":
                    self.assertEqual(actual["click"].getpixel((162, 191)), (8, 174, 148))
                    self.assertIsNone(ImageChops.difference(actual[0], actual[5]).getbbox())
                elif name == "beats":
                    media = compile_media(pretty, optimization=1)
                    times = [
                        event["start_frame"] / media.audio.sample_rate
                        for event in media.manifest["audio"]["events"]
                    ]
                    times.append(media.timing.end)
                    self.assertEqual(times, schedule[0])
                    for t, x in zip(times, (30, 75, 138, 210), strict=True):
                        self.assertEqual(actual[t].getpixel((x, 50)), (86, 125, 255))
                elif name == "orbit":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[8]).getbbox())
                    self.assertNotEqual(
                        actual[0].getpixel((360, 270)), actual[2].getpixel((360, 270))
                    )
                elif name == "west-lake":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[24]).getbbox())
                    self.assertIsNotNone(ImageChops.difference(actual[0], actual[12]).getbbox())
                    # At both views a foreground post passes in front of the lamp.
                    for t in (1.5, 21.5):
                        self.assertLess(actual[t].getpixel((600, 444))[1], 145)
                        self.assertGreater(actual[t].getpixel((588, 444))[1], 145)
                elif name == "astrolabe":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[24]).getbbox())
                    self.assertIsNotNone(ImageChops.difference(actual[7], actual[12]).getbbox())
                elif name == "blink":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[4.8]).getbbox())
                    self.assertEqual(actual[0].getpixel((180, 120)), (16, 44, 66))
                    self.assertNotEqual(actual[1.45].getpixel((180, 120)), (16, 44, 66))
                    self.assertIsNone(ImageChops.difference(actual[1.45], actual[3.82]).getbbox())
                elif name == "dial":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[4]).getbbox())
                    self.assertEqual(actual[1].getpixel((180, 130)), (255, 195, 99))
                elif name == "crane-lantern":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[8]).getbbox())
                    # The turquoise wings cross the silk, then pass behind the lantern.
                    region = (500, 215, 625, 320)
                    for t, visible in [(1.2, True), (5.2, False)]:
                        colors = actual[t].crop(region).getcolors(125 * 105)
                        pixels = sum(count for count, color in colors if color == (78, 220, 208))
                        self.assertEqual(pixels > 20, visible)
                elif name == "curve":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[4]).getbbox())
                    for i, p in enumerate([(36, 324), (180, 108), (324, 324)]):
                        self.assertEqual(actual[i].getpixel(p), (255, 182, 89))
                elif name == "summit":
                    self.assertIsNone(ImageChops.difference(actual[0], actual[7]).getbbox())
                    # The red cabin crosses the rear car, then passes in front of the tower.
                    self.assertEqual(actual[0].getpixel((230, 329)), (236, 71, 49))
                    self.assertEqual(actual[0.6].getpixel((466, 284)), (236, 71, 49))
                    self.assertNotEqual(actual[3].getpixel((713, 240)), actual[4.96].getpixel((713, 240)))
                elif name == "pelican":
                    self.assertEqual(actual[0].size, (1280, 720))
                    self.assertIsNone(ImageChops.difference(actual[0], actual[10]).getbbox())
                    # Track the webbed foot, front wheel reflector and first blink.
                    for point, color, before, after in [
                        ((620, 545), (255, 189, 71), 0, 0.25),
                        ((816, 459), (255, 159, 40), 0, 0.25),
                        ((665, 125), (22, 52, 84), 1.25, 1.32),
                    ]:
                        self.assertEqual(actual[before].getpixel(point), color)
                        self.assertNotEqual(actual[after].getpixel(point), color)
                    # The swallow crosses the sun as the pelican looks up.
                    for t, visible in [(0, False), (5.72, True)]:
                        colors = actual[t].crop((1010, 60, 1150, 200)).getcolors(140 * 140)
                        pixels = sum(count for count, color in colors if color == (34, 88, 136))
                        self.assertEqual(pixels > 100, visible)
                elif name == "08-pelican-import":
                    self.assertEqual(actual[0].size, (960, 720))
                    self.assertIsNone(ImageChops.difference(actual[0], actual[4.8]).getbbox())
                    # Track the webbed foot and amber reflector, independent of the scenery.
                    for point, color in [
                        ((462, 568), (255, 192, 68)),
                        ((593, 579), (255, 184, 63)),
                    ]:
                        self.assertNotEqual(actual[0].getpixel(point), actual[0.4].getpixel(point))
                        self.assertIn(color, [actual[t].getpixel(point) for t in (0, 0.4)])
                print(
                    f"{name}: {len(expected)} identical frames, {len(captured)} distinct compilations"
                )
        if os.getenv("VELA_RENDER_EVIDENCE") and len(evidence["cases"]) == len(CASES):
            Path(os.environ["VELA_RENDER_EVIDENCE"]).write_text(json.dumps(evidence, indent=2) + "\n")


if __name__ == "__main__":
    unittest.main()
