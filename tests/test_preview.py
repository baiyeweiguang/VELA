"""Optional end-to-end tests against installed Chromium with no network access."""

import base64
import hashlib
import importlib.util
import io
import json
import os
import shutil
import sys
import unittest
from contextlib import redirect_stderr
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler, preview
from vela.__main__ import main
from vela.preview import compare_frames, inspect_frames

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
    def test_invalid_pair_before_launch(self):
        for times, size, options in (
            ([], (60, 30), {}),
            ([float("nan")], (60, 30), {}),
            ([0], (0, 30), {}),
            ([0], (60.5, 30), {}),
            ([0], (60,), {}),
            ([0], (8192, 8192), {}),
            ([0], (60, 30), {"threshold": 256}),
            ([0], (60, 30), {"region": (0, 0, 70, 1)}),
        ):
            with self.subTest(times=times, size=size, options=options), self.assertRaises(ValueError):
                compare_frames(b"", b"", times, size=size, **options)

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

    def test_region_trace_and_reference_png(self):
        from PIL import Image

        vm = Compiler(SOURCE, strict_svg=True)
        svg = vm.compile(svg_only=True)
        opts = {"region": (40, 0, 2, 3), "width": 160}
        png, report = inspect_frames(vm, svg, [1], **opts)
        self.assertEqual(report["nodes"][0]["affected_pixels"], 6)
        with Image.open(io.BytesIO(png)) as img:
            self.assertEqual(img.size, (160, 80))
            self.assertEqual(img.getpixel((45, 4)), (255, 255, 255, 255))
            self.assertEqual(img.getpixel((30, 4))[3], 0)

        _, reference = inspect_frames(vm, svg, [0], reference=png, **opts)
        self.assertEqual(reference["reference_sha256"], hashlib.sha256(png).hexdigest())
        _, pair = inspect_frames(vm, svg, [0, 1], threshold=5, **opts)
        for result in (reference, pair):
            self.assertEqual(result["changed_pixels"], 6)
            self.assertEqual(result["bbox"], (40, 0, 42, 3))

    def test_synchronized_seeks_reuse_pages_and_deliver_pngs(self):
        from PIL import Image

        left = b"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 30">
          <rect x="6" width="10" height="5" fill="red">
            <animate attributeName="opacity" begin="1s" dur="2s"
              values="1;0;1" keyTimes="0;.25;1"/>
          </rect>
        </svg>"""
        right = left.replace(b"1;0;1", b"1;1;1")

        def save(index, a, b, diff):
            for data in a, b, diff:
                with Image.open(io.BytesIO(data)) as image:
                    self.assertEqual(image.size, (60, 30))
                    self.assertEqual(image.format, "PNG")
            return index

        with patch("vela.preview._open_page", wraps=preview._open_page) as opened:
            result = compare_frames(left, right, iter([1.5, 1, 1.5]), size=(60, 30), save=save)
        self.assertEqual(opened.call_count, 2)
        self.assertIs(opened.call_args_list[0].args[0], opened.call_args_list[1].args[0])
        self.assertFalse(result["samples_equal"])
        self.assertFalse(result["scripts"] or result["external_resources"] or result["browser_messages"])
        self.assertEqual(result["changed_frames"], 2)
        frames = result["frames"]
        self.assertEqual([f["files"] for f in frames], [0, 1, 2])
        self.assertEqual([f["actual_times"] for f in frames], [[1.5, 1.5], [1, 1], [1.5, 1.5]])
        self.assertEqual([f["changed_pixels"] for f in frames], [50, 0, 50])
        self.assertEqual(frames[0]["bbox"], (6, 0, 16, 5))

    def test_compare_css_scripts_and_threshold(self):
        svg = b"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 30">
            <style>@keyframes slide { to {transform: translateX(20px)} }
              rect {animation: slide 2s linear infinite}</style>
            <rect width="10" height="5" fill="red"/>
        </svg>"""
        scripted = svg.replace(b"</svg>", b"<script>document.documentElement.remove()</script></svg>")
        self.assertTrue(compare_frames(svg, scripted, [0, 1], size=(60, 30))["samples_equal"])
        changed = svg.replace(b"red", b"#fe0000")
        result = compare_frames(svg, changed, [1], size=(60, 30), region=(12, 0, 10, 5), threshold=1)
        sample, = result["frames"]
        self.assertEqual(sample["max_delta"], 1)
        self.assertIsNone(sample["bbox"])
        self.assertNotIn("files", sample)

    def check_visual(self, source, *, save=False, ok=True):
        with TemporaryDirectory() as tmp:
            scene = Path(tmp) / "sample.vela"
            scene.write_text(source, encoding="utf-8")
            args = ["check", str(scene), "--visual", "--json-errors"]
            report = Path(tmp) / "results.json"
            if save:
                args.extend(["--manifest", str(report)])
            with patch.dict(os.environ, VELA_PYTHON=sys.executable), redirect_stderr(io.StringIO()) as log:
                status = main(args)
            self.assertEqual(status, 0 if ok else 1, log.getvalue())
            result = json.loads(log.getvalue())
            if save:
                return result, json.loads(report.read_text(encoding="utf-8"))
            return result["visual"]

    def test_uncontracted_frame_risks_and_macro_attribution(self):
        src = """!vela 0.8;
        macro label(x){text $x 22 id=label font-size=20 {|Overflow|}}
        svg "0 0 320 180" {
            label(310);
            text 12 84 id=hidden font-size=20 {|Covered|}
            rect 0 40 160 60 fill=blue id=cover;
            rect 185 100 40 40 id=blink fill=red {
                animate opacity values="1;1;0;1;1" keyTimes="0;.011;.016;.021;1" dur=1s repeatCount=indefinite;
            }
        }"""
        summary, manifest = self.check_visual(src, save=True)
        self.assertEqual(summary["visual"]["status"], "risk")
        self.assertNotIn("crop_png", str(summary))
        report = manifest["visual"]
        self.assertTrue(report["source_map"])
        self.assertFalse(report["scripts"] or report["external_resources"])
        self.assertEqual(report["browser_starts"], 1)
        self.assertLessEqual(len(report["times"]), 16)
        issues = {r["kind"]: r for r in report["risks"]}
        self.assertAlmostEqual(issues["disappearance"]["time"], .016, places=5)
        self.assertEqual(issues["covered-text"]["other"]["id"], "cover")
        label = issues["text-overflow"]["object"]["source"]
        self.assertEqual(label["calls"][0]["name"], "label")
        self.assertEqual(label["line"], 2)
        self.assertTrue(base64.b64decode(issues["covered-text"]["crop_png"]).startswith(b"\x89PNG"))

    def test_static_success_is_only_sampled(self):
        report = self.check_visual("!vela 0.8; svg {circle 20 20 5;}")
        self.assertEqual(report["status"], "sampled")
        self.assertEqual(report["times"], [0])
        self.assertEqual(report["risks"], [])

    def assert_phase_coverage(self, report, periods):
        self.assertEqual(report["evidence"], "sampled")
        self.assertLessEqual(len(report["times"]), 16)
        self.assertEqual(report["browser_starts"], 1)
        for period in periods:
            phases = sorted(t % period / period for t in report["times"])
            gap = max(b - a for a, b in zip(phases, phases[1:] + [1 + phases[0]]))
            self.assertLessEqual(gap, .26, (period, phases))

    def test_express_spreads_seeks_over_six_cycles(self):
        path = Path(__file__).parent / "fixtures/verification/express.vela"
        report = self.check_visual(path.read_text(encoding="utf-8"))
        self.assert_phase_coverage(report, (.5, 1, 1.6, 2, 4, 8))
        self.assertEqual(report["coverage"]["seam"]["reset"]["times"], [8, 0])
        # Narrow blinks remain candidates alongside the faster pedal phases.
        self.assertTrue(any(abs(t - 5.432) < .001 for t in report["times"]))

    def test_tailwind_rechecks_reset_and_all_seven_anchor_pairs(self):
        path = Path(__file__).parent / "fixtures/verification/tailwind.vela"
        # Restore the early artwork's small, fast repeating tiles. The
        # sparse 0.917 s pose used to be flagged as a visible jump.
        src = (path.read_text(encoding="utf-8")
               .replace("width=1572;", "width=800;")
               .replace("slide(width,T/(j+1))", "slide(width,T/(3+2*j))")
               .replace("i<86;", "i<48;").replace("k=-1;k<2;", "k=-1;k<3;"))
        # Only the anchor block is needed here. The entire contract suite
        # runs in PelicanRegression without a browser.
        report = self.check_visual(src.split('  @("starboard-sole")(0)')[0] + "}")
        self.assertEqual(report["risks"], [])
        self.assertFalse(report["truncated"])
        self.assertEqual(report["browser_starts"], 1)
        coverage = report["coverage"]
        jump = next(r for r in coverage["jump_checks"] if r["id"]=="sea1")
        gradual, reset = jump["edges"]
        self.assertEqual(gradual["status"], "gradual")
        self.assertEqual(reset["status"], "no-visible-jump")
        self.assertLess(reset["times"][1], 1.6)
        self.assertGreaterEqual(reset["times"][2], 1.6)
        self.assertGreater(reset["displacement"], 790)
        self.assertLess(reset["excess"]["mean_delta"], 1)
        self.assertEqual(coverage["screenshots"], len(report["times"])+4)
        replay = coverage["anchor_replay"]
        self.assertEqual((replay["evidence"],replay["seeks"],replay["skipped"]), ("sampled",961,0))
        self.assertEqual(len(replay["checks"]), 7)
        for i, row in enumerate(replay["checks"]):
            self.assertEqual((row["condition"],row["samples"]), (i,961))
            self.assertLess(row["max"], [.01, .15, .15, .2, .2, .2, .2][i])
            self.assertLess(row["max_time"], 8)
            self.assertLessEqual(row["excess"], replay["allowance"])

    def test_discrete_jump_keeps_local_evidence_and_crops_private(self):
        src = """!vela 0.8;
        svg "0 0 240 110" {
          rect 20 20 40 40 id=dot {
            animate x values="20;20;160;20;20" keyTimes="0;.38;.4;.42;1"
                dur=1s calcMode=discrete repeatCount=indefinite;
          }
        }"""
        brief, saved = self.check_visual(src,save=True)
        self.assertNotIn("crop_png",str(brief))
        report = saved["visual"]
        risk = next(r for r in report["risks"] if r["kind"]=="position-jump")
        self.assertEqual(risk["object"]["id"], "dot")
        self.assertAlmostEqual(risk["time"], .4, places=3)
        self.assertTrue(base64.b64decode(risk["crop_png"]).startswith(b"\x89PNG"))
        self.assertEqual(risk["crop_times"][1],risk["time"])
        self.assertLess(risk["crop_times"][0],risk["time"])
        edge = report["coverage"]["jump_checks"][0]["edges"][0]
        self.assertEqual(edge["status"], "visible")
        self.assertEqual(edge["excess"]["max_delta"],255)

    def test_anchor_replay_respects_viewbox_and_time_domain(self):
        src = """!vela 0.8;
        svg "10 10 100 60" width=200 height=120 {
            g id=a {animateTransform transform translate from="0 0" to="8 0" dur=1s repeatCount=indefinite;}
            g id=b {}
        }
        !verify artifact {
          ∀ t ∈ [0,.5) {
            ‖@a*[0,0]-@b*[0,0]‖ ≤ 4;
            ‖@a*[0,0]-@b*[0,0]‖ ≤ px(8);
          }
          ∀ t ∈ [0,1], ‖@a*[t,0]-@b*[0,0]‖ ≤ 9;
        }"""
        r = self.check_visual(src)
        replay = r["coverage"]["anchor_replay"]
        self.assertEqual(replay["seeks"],61)
        user, pixels = replay["checks"]
        for row, peak in [(user,4),(pixels,8)]:
            self.assertLess(row["max_time"],.5)
            self.assertAlmostEqual(row["max"],peak,places=3)
            self.assertLessEqual(row["excess"], replay["allowance"])
        self.assertEqual(r["coverage"]["screenshots"], len(r["times"]))

    def test_browser_rounding_risk_does_not_change_exact_proof(self):
        # Adjacent integers at the binary64 boundary coincide as DOMPoints.
        src = """!vela 0.8;
        svg "0 0 200 100" width=200 height=100 {
          rect 0 0 50 50;
          g id=a {} g id=b {}
        }
        !verify artifact {
          ∀ t ∈ [0,1), ‖@a*[9007199254740993,0]-@b*[9007199254740992,0]‖ = 1;
        }"""
        _, manifest = self.check_visual(src, save=True)
        self.assertEqual(manifest["verification"]["claims"][0]["status"], "proved")
        visual = manifest["visual"]
        self.assertEqual(visual["coverage"]["anchor_replay"]["seeks"], 1)
        risk = next(r for r in visual["risks"] if r["kind"] == "anchor-drift")
        self.assertEqual(risk["objects"], ["a", "b"])
        self.assertEqual((risk["measured"], risk["bounds"]), (0, [1, 1]))

    def test_fast_period_without_knots_and_short_flash(self):
        report = self.check_visual("""!vela 0.8;
        svg "0 0 200 90" {
            rect 5 5 30 30 id=blink {
                animate opacity values="1;1;0;1;1" keyTimes="0;.5001;.5004;.5007;1"
                    dur=16s repeatCount=indefinite;
            }
            g {
                animateTransform transform rotate from="0 120 45" to="360 120 45"
                    dur=125ms repeatCount=indefinite;
                rect 120 42 30 6;
            }
        }""")
        self.assert_phase_coverage(report, (.125, 16))
        self.assertTrue(report["coverage"]["loop"])
        self.assertIn("disappearance", {r["kind"] for r in report["risks"]})

    def test_loop_reset_and_periodic_translation(self):
        src = """!vela 0.8;
        svg "0 0 180 90" {
          g {
            animateTransform transform translate from="0 0" to="-180 0" dur=1s repeatCount=indefinite;
            rect 50 30 40 40 fill=red;
            rect 230 30 40 40 fill=red;
          }
        }"""
        normal = self.check_visual(src)
        bad = self.check_visual(src.replace("230 30", "290 30"))
        self.assertEqual(normal["status"], "sampled")
        self.assertLess(normal["coverage"]["seam_sample"][0], 1)
        self.assertIn("loop-jump", {r["kind"] for r in bad["risks"]})
        seam = bad["coverage"]["seam"]
        self.assertEqual(seam["evidence"], "sampled")
        self.assertEqual(seam["times"], bad["coverage"]["seam_sample"])
        self.assertGreater(seam["excess"]["mean_delta"], normal["coverage"]["seam"]["excess"]["mean_delta"])
        self.assertEqual(seam["max_delta"], 255)
        self.assertEqual(seam["reset"]["changed_pixels"], 0)
        self.assertEqual(bad["coverage"]["screenshots"], len(bad["times"]))

    def test_composite_evidence_preserves_the_contract_verdict(self):
        src = """!vela 0.8;
        svg "0 0 120 80" width=120 height=80 {
          rect 5 5 30 30 fill=red {
            animate x from=5 to=70 dur=1s repeatCount=indefinite;
          }
        }
        !verify artifact {svg(0) = svg(1⁻);}
        """
        for body, code in [(src, "E_VERIFY"),
                           (src.replace("rect 5 5 30 30", "rect 5 5 30 30 stroke=black"), "E_VERIFY_UNKNOWN")]:
            err, manifest = self.check_visual(body, save=True, ok=False)
            self.assertEqual(err["code"], code)
            evidence = manifest["visual"]
            self.assertEqual(evidence["selection"], "composite")
            self.assertEqual(evidence["evidence"], "sampled")
            self.assertEqual(evidence["claim_status"], err["verification"]["status"])
            self.assertEqual(len(evidence["times"]), 2)
            self.assertGreater(evidence["times"][-1], .99)
            self.assertLess(evidence["times"][-1], 1)
            self.assertGreater(evidence["difference"]["changed_pixels"], 100)
            self.assertEqual(evidence["difference"]["max_delta"], 255)

    def test_witness_crop_only_in_explicit_visual_file(self):
        src = """!vela 0.8;
        svg "0 0 100 60" width=200 height=120 {
            rect 0 10 12 12 id=a {
              animate x values="0;80;0" dur=2s repeatCount=indefinite;
            }
            rect 40 10 12 12 id=b;
        }
        !verify artifact {∀ t ∈ [0,2), @a ∩ @b = ∅;}
        """
        err, manifest = self.check_visual(src, save=True, ok=False)
        self.assertEqual(err["code"], "E_VERIFY")
        self.assertNotIn("crop_png", str(err))
        self.assertEqual(manifest["verification"]["claims"][0]["status"], "counterexample")
        report = manifest["visual"]
        self.assertEqual(report["selection"], "witness")
        self.assertEqual(report["times"], [.5])
        self.assertEqual(report["objects"], ["a", "b"])
        self.assertEqual(len(report["boxes"]), 2)
        self.assertEqual(report["browser_starts"], 1)
        self.assertTrue(base64.b64decode(report["crop_png"]).startswith(b"\x89PNG"))
