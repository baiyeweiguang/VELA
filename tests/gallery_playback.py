"""Offline, same-document checks for the published SVGs. Run as a script."""
import hashlib
import math
from io import BytesIO
import os
from pathlib import Path
import shutil
import tempfile
import unittest

from PIL import Image
from playwright.sync_api import sync_playwright

ROOT = Path(os.environ.get("VELA_GALLERY", Path(__file__).resolve().parents[1] / "examples"))
# Seconds per cycle and two phases with distinct painted poses.
LOOPS = {
    "astrolabe": (24, .4, 4.7), "blink": (4.8, .1, 1.46),
    "crane-lantern": (8, 1.2, 5.2), "css": (5, .1, 2.3),
    "curve": (4, .1, 1.1), "dial": (4, .1, 1.6),
    "orbit": (8, .1, 2.1), "pelican": (10, .1, 1.32),
    "summit": (7, .6, 3), "viaduct": (14, .1, 2.3),
    "west-lake": (24, 1.5, 12),
    "3d/moon-jelly": (8, .2, 2.7), "3d/planetary-drive": (8, .3, 2.7),
    "3d/planetary-reducer": (14, .2, 5.4), "3d/twilight-beacon": (12, .2, 3.1),
}
STILLS = {"branches", "filter", "text-foreign", "reflection", "visibility"}
EVENT = "motion" if (ROOT / "motion.svg").exists() else "smil"


class Playback(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        pw = sync_playwright().start()
        cls.addClassCleanup(pw.stop)
        browser = pw.chromium.launch(executable_path=shutil.which("chromium"),
                                     args=["--disable-partial-raster"])
        cls.addClassCleanup(browser.close)
        cls.page = browser.new_page(offline=True, viewport={"width": 1920, "height": 1200},
                                    device_scale_factor=.5)
        cls.page.set_default_timeout(30000)
        print("Chromium", browser.version)

    def load(self, name):
        self.page.goto((ROOT / (name + ".svg")).resolve().as_uri())
        self.assertEqual(self.page.evaluate("document.contentType"), "image/svg+xml")
        self.page.evaluate("document.fonts.ready")
        self.page.screenshot()  # warm the compositor before comparing pixels

    def seek(self, t):
        self.page.evaluate("""async t => {
            const root = document.documentElement;
            root.pauseAnimations();
            root.setCurrentTime(t);
            for (const a of document.getAnimations()) { a.pause(); a.currentTime = 1000*t; }
            await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
        }""", t)

    def shot(self, t):
        self.seek(t)
        return hashlib.sha256(self.page.screenshot()).hexdigest()

    def test_occlusion(self):
        self.page = self.page.context.browser.new_page(offline=True)
        self.addCleanup(self.page.close)

        def frame(t):
            self.seek(t)
            return Image.open(BytesIO(self.page.screenshot())).convert("RGB")

        self.page.set_viewport_size({"width": 1200, "height": 800})
        self.load("west-lake")
        for t in (1.5, 21.5):
            lamp = frame(t)
            self.assertLess(lamp.getpixel((600, 444))[1], 145)
            self.assertGreater(lamp.getpixel((588, 444))[1], 145)
        self.page.set_viewport_size({"width": 960, "height": 640})
        self.load("crane-lantern")
        for t, visible in ((1.2, True), (5.2, False)):
            wings = frame(t).crop((500, 215, 625, 320))
            colors = {color: n for n, color in wings.getcolors(125 * 105)}
            self.assertEqual(colors.get((78, 220, 208), 0) > 20, visible)
        self.page.set_viewport_size({"width": 960, "height": 540})
        self.load("summit")
        self.assertEqual(frame(0).getpixel((230, 329)), (236, 71, 49))
        self.assertEqual(frame(.6).getpixel((466, 284)), (236, 71, 49))
        self.assertNotEqual(frame(3).getpixel((713, 240)), frame(4.96).getpixel((713, 240)))

    def test_reducer_shared_vertex(self):
        # Mesh 7, vertex 145: radius 21.2 at 10 degrees plus 26 degrees
        # assembly rotation, z=-160. Project the eased axial translation
        # using the source camera. Find incident faces by both endpoint
        # poses, independently of path indices, paint order and SMIL mode.
        def project(t):
            u = (t - 1.2) / 2.45
            z = 178.5 - 263.5 * u * u * (3 - 2 * u) - 160
            x, y = 21.2 * math.cos(math.radians(36)), 21.2 * math.sin(math.radians(36))
            h = math.hypot(850, 530)
            return (858 + 3.14 * (530*x + 850*z) / h,
                    572 + 3.14 * (330*(-850*x + 530*z)/h - h*y) / math.hypot(h, 330))

        self.load("3d/planetary-reducer")
        page = self.page
        count = page.evaluate("""([a,b]) => {
            const r = document.documentElement;
            r.pauseAnimations();
            const near = (p, [x,y]) => {
                const v = p.getPointAtLength(0);
                return p.checkVisibility() && Math.hypot(v.x-x,v.y-y)<.01;
            };
            r.setCurrentTime(2.7);
            const paths = [...document.querySelectorAll("path")].filter(p=>near(p,a));
            r.setCurrentTime(2.9);
            const faces = paths.filter(p=>near(p,b));
            window.vertex = () => [r.getCurrentTime(), ...faces.map(p=>{
                const {x,y}=p.getPointAtLength(0);
                return [x,y,p.checkVisibility()];
            })];
            return faces.length;
        }""", [project(2.7), project(2.9)])
        self.assertGreaterEqual(count, 2)

        def check(row):
            t, *points = row
            for x, y, visible in points:
                self.assertTrue(visible)
                self.assertLess(math.dist(points[0][:2], (x, y)), .01, row)
                # The source is cubic and the intervals are 100 ms long.
                self.assertLess(math.dist(project(t), (x, y)), .4, row)

        for t in [2.7, 2.75, 2.799, 2.8, 2.800001, 2.801, 2.85, 2.9]:
            check(page.evaluate("t=>{document.documentElement.setCurrentTime(t);return vertex()}", t))
        rows = page.evaluate("""async () => {
            const r=document.documentElement, rows=[];
            r.setCurrentTime(2.62);
            r.unpauseAnimations();
            await new Promise(done=>{
                function frame(){
                    const t=r.getCurrentTime();
                    if(t>=2.7 && t<=2.9) rows.push(vertex());
                    if(t>2.9) done(); else requestAnimationFrame(frame);
                }
                requestAnimationFrame(frame);
            });
            return rows;
        }""")
        self.assertGreaterEqual(len(rows), 2)
        for row in rows:
            check(row)

    def test_cycles(self):
        for name, (period, a, b) in LOOPS.items():
            with self.subTest(name=name):
                self.load(name)
                first = self.shot(a)
                self.assertNotEqual(first, self.shot(b))
                self.assertNotEqual(self.shot(period+a), self.shot(period+b))
                self.assertEqual(first, self.shot(a))
                self.assertEqual(self.shot(0), self.shot(period))

    def test_stills(self):
        for name in STILLS:
            with self.subTest(name=name):
                self.load(name)
                self.assertEqual(self.shot(0), self.shot(1.46))

    def test_autoplay(self):
        # The README image context disables scripts and does not expose a
        # seekable SVG document. Exercise the natural clock in both contexts.
        with tempfile.TemporaryDirectory() as folder:
            host = Path(folder, "index.html")
            for name in [*LOOPS, "beats", EVENT, *sorted(STILLS)]:
                for embedded in (False, True):
                    with self.subTest(name=name, embedded=embedded):
                        if embedded:
                            uri = (ROOT / (name + ".svg")).resolve().as_uri()
                            host.write_text(f'<img width="800" src="{uri}">')
                            self.page.goto(host.as_uri())
                            self.page.evaluate("document.images[0].decode()")
                            self.assertGreater(self.page.evaluate("document.images[0].naturalWidth"), 0)
                            self.page.screenshot()
                        else:
                            self.load(name)
                        first = self.page.screenshot()
                        # Blink is closed briefly. The reducer starts with a hold.
                        frames = 85 if name == "blink" else 12 if name not in STILLS else 3
                        for i in range(frames):
                            self.page.wait_for_timeout(25 if name == "blink" else 180)
                            changed = self.page.screenshot() != first
                            if changed:
                                break
                        print(name, "img" if embedded else "direct", "moving" if changed else "still")
                        self.assertEqual(changed, name not in STILLS)

    def test_finite(self):
        self.load("beats")
        for t, x in ((0, 30), (.5, 75), (1.2, 138), (2.2, 210), (4.4, 210)):
            self.shot(t)
            self.assertAlmostEqual(self.page.locator("circle[r='10']").evaluate(
                "c => c.cx.animVal.value"), x, delta=.01)
        self.load(EVENT)
        self.assertNotEqual(self.shot(.2), self.shot(3.1))
        self.assertEqual(self.shot(8.2), self.shot(9.4))
        self.page.locator("#trigger").click()
        fill = "getComputedStyle(document.querySelector('circle:last-of-type')).fill"
        # Chromium queues the SMIL event for the next paint even on a paused root.
        self.shot(9.45)
        self.assertEqual(self.page.evaluate(fill), "rgb(168, 85, 247)")
        self.shot(10.87)
        self.assertEqual(self.page.evaluate(fill), "rgb(168, 85, 247)")
        self.shot(10.93)
        self.assertEqual(self.page.evaluate(fill), "rgb(148, 163, 184)")

    def test_pause(self):
        self.load("css")
        def position():
            return self.page.locator("#satellite").bounding_box()
        self.page.locator("#button").click()
        self.page.wait_for_timeout(150)
        self.assertEqual(self.page.locator("#button").get_attribute("aria-label"), "Resume animation")
        paused = position()
        self.page.wait_for_timeout(280)
        self.assertEqual(paused, position())
        self.page.locator("#button").click()
        self.page.wait_for_timeout(310)
        self.assertEqual(self.page.locator("#button").get_attribute("aria-label"), "Pause animation")
        self.assertNotEqual(paused, position())

    def test_scoped_click(self):
        from vela import compile_svg
        src = (Path(__file__).parent / "fixtures/events/scoped-click.vela").read_text()
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "scoped.svg")
            path.write_bytes(compile_svg(src, strict_svg=True, strict_refs=True, seed=0))
            self.page.goto(path.as_uri())

            def colors(t):
                self.seek(t)
                return self.page.locator("circle[id$='lamp']").evaluate_all(
                    "nodes=>nodes.map(node=>getComputedStyle(node).fill)")

            blue, green = "rgb(0, 0, 255)", "rgb(0, 255, 0)"
            self.assertEqual(colors(.1), [blue, blue])
            self.page.locator("#p--trigger").click()
            self.assertEqual(colors(.5), [green, blue])
            self.assertEqual(colors(1.2), [blue, blue])
            self.page.locator("#q--trigger").click()
            self.assertEqual(colors(1.5), [blue, green])
            self.assertEqual(colors(2.3), [blue, blue])

    def test_native_click(self):
        from vela import Compiler, compile_svg, format_source
        src = """vela! 0.9; svg! "0 0 12 10" width=360 height=300 {
            circle! 1 5 1 {animate! cx from=1 to=9 dur=2s begin=click;} }"""
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "click.svg")
            for fill, end in (("", 1), (" fill=freeze", 9)):
                code = src.replace("begin=click", "begin=click" + fill)
                svg = compile_svg(code, strict_svg=True)
                self.assertEqual(svg, compile_svg(format_source(code, True)))
                self.assertIn(b'<animate attributeName="cx"', svg)
                path.write_bytes(svg)
                self.page.goto(path.as_uri())
                self.assertEqual(self.shot(0), self.shot(3))
                self.page.locator("circle").click()
                for t, x in ((4, 5), (4.99, 8.96), (5.1, end)):
                    self.shot(t)
                    actual = self.page.locator("circle").evaluate("c=>c.cx.animVal.value")
                    self.assertAlmostEqual(actual, x, delta=.01)
                pose, _ = Compiler(code).compile(target="program").evaluate("svg", at=0)
                self.assertNotIn(b"<animate", pose)


if __name__ == "__main__":
    unittest.main()
