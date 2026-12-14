"""Optional end-to-end tests against installed Chromium with no network access."""

import hashlib
import importlib.util
import io
import json
import shutil
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler
from vela.__main__ import main
from vela.preview import inspect_frames

AVAILABLE = (
    importlib.util.find_spec("playwright")
    and importlib.util.find_spec("PIL")
    and (shutil.which("chromium") or shutil.which("chromium-browser"))
)

SOURCE = """!vela 0.3;
macro tile() { use #tile { animate x values=$(t=>40*t); } }
svg "0 0 80 40" {
  defs {rect 0 0 10 10 id=tile fill=white;}
  !timeline dur=2s samples=4 { tile(); }
  rect 0 0 5 10 fill=black;
  script { !text "document.documentElement.remove()"; }
}
"""


class PreviewParameters(unittest.TestCase):
    def test_invalid_before_launch(self):
        vm = Compiler(SOURCE)
        svg = vm.compile()
        for times, options in (
            ([float("nan")], {}),
            ([-1], {}),
            ([], {}),
            ([0], {"probe": 65}),
            ([0], {"width": 8193}),
            ([0, 1], {"threshold": 256}),
            ([0], {"region": (75, 20, 10, 10)}),
        ):
            with self.subTest(options=options), self.assertRaises(ValueError):
                inspect_frames(vm, svg, times, **options)


@unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
class PreviewTests(unittest.TestCase):
    def test_sampled_matrix_rotates_while_travelling_along_a_path(self):
        from PIL import Image

        src = """!vela 0.3;
        const p=new Path2D("M10 20 H50");
        svg $([0,0,60,40]) {
          !timeline dur=2s samples=4 fill=freeze {
            rect 0 -2 10 4 fill=red transform=$(t=>{
              const {x,y}=p.getPointAtLength(t*p.getTotalLength());
              const c=Math.cos(Math.PI*t), h=Math.sin(Math.PI*t);
              return matrix([1,0,0,1,x,y])*matrix([c,h,-h,c,0,0]);
            });
          }
        }"""
        vm = Compiler(src, strict_svg=True)
        svg = vm.compile()
        png, report = inspect_frames(vm, svg, [1])
        self.assertFalse(report["browser_messages"])
        frame = Image.open(io.BytesIO(png)).convert("RGBA")
        # At half time the rectangle points down from (30,20).
        self.assertEqual(frame.getpixel((30, 27)), (255, 0, 0, 255))
        self.assertNotEqual(frame.getpixel((37, 20))[:3], (255, 0, 0))
        self.assertNotEqual(frame.getpixel((14, 20))[:3], (255, 0, 0))

    def test_smil_and_occlusion(self):
        from PIL import Image

        vm = Compiler(SOURCE, strict_svg=True, strict_refs=True)
        svg = vm.compile()
        png, d = inspect_frames(vm, svg, [0, 1], threshold=4, probe=4)
        self.assertEqual(Image.open(io.BytesIO(png)).size, (80, 40))
        self.assertEqual(d["changed_pixels"], 150)
        self.assertEqual(d["bbox"], (5, 0, 30, 10))
        self.assertEqual(d["max_delta"], 255)
        self.assertEqual(d["svg_sha256"], hashlib.sha256(svg).hexdigest())
        node = d["nodes"][0]
        self.assertEqual(node["resolved_pixels"], 150)
        self.assertEqual(node["name"], "use")
        self.assertEqual(node["calls"][0]["name"], "tile")
        self.assertEqual(node["animations"][0]["line"], 2)
        self.assertEqual(node["references"][0]["line"], 4)
        self.assertFalse(d["scripts"])

    def test_mesh_moves_from_behind_a_panel_to_the_front(self):
        from PIL import Image

        src = """!vela 0.3;
        svg "0 0 180 120" {
          !timeline dur=4s samples=4 fill=freeze {
            !space3d {
              !camera 0 0 9;
              !intrinsic 180 180;
              plane -3 -2 0 6 4 viewBox="0 0 60 40" transform=$(t=>"rotateY("+60*t+")") {
                rect 0 0 60 40 fill=blue;
                rect 5 4 50 32 fill=gold;
              }
              mesh $([[-.4,-1,0],[.4,-1,0],[.4,1,0],[-.4,1,0]]) $([[0,1,2,3]])
                transform=$(t=>"translate(0 0 "+(8*t-3)+")") fill=red;
            }
          }
        }"""
        vm = Compiler(src, strict_svg=True, strict_refs=True, optimization=2)
        out = vm.compile()
        # At the centre the mesh crosses the panel at t = 3/8 (1.5 seconds).
        gold, red = (255, 215, 0), (255, 0, 0)
        for time, center in [(0.1, gold), (1.4, gold), (1.9, red), (2.1, red)]:
            data, report = inspect_frames(vm, out, [time])
            self.assertFalse(report["browser_messages"])
            im = Image.open(io.BytesIO(data)).convert("RGB")
            self.assertEqual(im.getpixel((90, 60)), center)
            # Both sides of the clipping edge remain flat gold across triangle joins.
            for left in (60, 105):
                colors = im.crop((left, 48, left + 14, 72)).getcolors()
                self.assertEqual(colors, [(336, (255, 215, 0))])

    def test_translucent_decal_does_not_accumulate_at_triangle_seams(self):
        from PIL import Image

        vm = Compiler(
            """!vela 0.3;
        svg "0 0 180 120" {
          !timeline dur=2s samples=2 fill=freeze {
            !space3d {
              !camera 0 0 9;
              !intrinsic 180 180;
              !light direction=$(t=>[0,0,1]) ambient=$(t=>t);
              plane -3 -2 0 6 4 viewBox="0 0 60 40" fill=#fff transform="rotateY(40)" {
                rect 0 0 60 40 fill=black opacity=.5;
              }
            }
          }
        }""",
            strict_refs=True,
            strict_svg=True,
            optimization=1,
        )
        out = vm.compile()
        self.assertEqual(vm.byte_count, len(out))
        # Light varies continuously between the original samples.
        for t, expected in ((0, 97), (0.75, 109), (2.2, 127)):
            png, _ = inspect_frames(vm, out, [t])
            region = Image.open(io.BytesIO(png)).convert("L").crop((65, 45, 112, 75))
            lo, hi = region.getextrema()
            self.assertLessEqual(max(abs(lo - expected), abs(hi - expected)), 1)

    def test_css_and_threshold(self):
        vm = Compiler("""!vela 0.3; svg "0 0 80 40" {
            style { !text "@keyframes slide {to{transform:translateX(40px)}} rect{animation:slide 2s linear infinite}"; }
            rect 0 0 10 10 fill=red;
        }""")
        svg = vm.compile()
        _, d = inspect_frames(vm, svg, [1, 0], probe=1)
        self.assertEqual(d["bbox"], (0, 0, 30, 10))
        self.assertEqual(d["changed_pixels"], 200)
        self.assertEqual(d["nodes"][0]["css_animations"], ["slide"])
        self.assertEqual(d["nodes"][0]["styles"][0]["line"], 2)
        self.assertEqual(d["actual_times"], [1, 0])
        _, d = inspect_frames(vm, svg, [0, 1], threshold=255)
        self.assertEqual(d["changed_pixels"], 0)
        self.assertIsNone(d["bbox"])

    def test_cli_region_and_trace(self):
        from PIL import Image

        with TemporaryDirectory() as path:
            src = Path(path) / "input.vela"
            png = Path(path) / "img.png"
            report = Path(path) / "map.json"
            src.write_text(SOURCE, encoding="utf-8")
            opts = [
                str(src),
                "-o",
                str(png),
                "--strict-svg",
                "--region",
                "40",
                "0",
                "2",
                "3",
                "--width",
                "160",
                "--report",
                str(report),
            ]
            self.assertEqual(main(["render", *opts, "--time", "1"]), 0)
            d = json.loads(report.read_bytes())
            self.assertEqual(d["nodes"][0]["affected_pixels"], 6)
            with Image.open(png) as img:
                self.assertEqual(img.size, (160, 80))
                self.assertEqual(img.getpixel((45, 4)), (255, 255, 255, 255))
                self.assertEqual(img.getpixel((30, 4))[3], 0)
            baseline = Path(path) / "base.png"
            baseline.write_bytes(png.read_bytes())
            self.assertEqual(main(["diff", *opts, "--time", "0", "--against", str(baseline)]), 0)
            d = json.loads(report.read_bytes())
            self.assertEqual(d["changed_pixels"], 6)
            self.assertEqual(
                d["reference_sha256"], hashlib.sha256(baseline.read_bytes()).hexdigest()
            )
            self.assertEqual(main(["diff", *opts, "--time", "0", "1", "--threshold", "5"]), 0)
            d = json.loads(report.read_bytes())
            self.assertEqual(d["changed_pixels"], 6)
            self.assertEqual(d["bbox"], [40, 0, 42, 3])
