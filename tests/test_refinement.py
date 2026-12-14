"""Visibility probes must not change the program's execution or unrelated tracks."""

import io
import math
import unittest
from itertools import pairwise
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError
from vela.preview import inspect_frames

from .test_dynamic3d import BACKENDS, animated, tracks
from .test_preview import AVAILABLE
from .test_space import space

CROSSING = """
    rect -1 -1 1 2 2 fill=red;
    point -4 0 0 r=3 fill=blue transform=$((t,i)=>{
      Math.random();
      return "translate("+8*t+" 0 0)";
    });
    line -4 2 0 -3 2 0 stroke=blue stroke-width=4 transform=$(t=>"translate("+6*t+" 0 0)");
"""
CLOCK = "dur=1s samples=1 fill=freeze"


class Refinement(unittest.TestCase):
    def compare(self, src, level=0):
        reference = None
        for backend, engine in BACKENDS:
            vm = Compiler(
                src,
                backend=backend,
                backend3d=engine,
                strict_refs=True,
                strict_svg=True,
                seed=71,
                optimization=level,
            )
            out = vm.compile()
            self.assertEqual(len(out), vm.byte_count)
            self.assertFalse(vm.warnings)
            result = out, vm.steps, vm.allocated, vm.random_calls, vm.backend3d.counters
            if reference is not None:
                self.assertEqual(result, reference)
            reference = result
        return vm, ET.fromstring(out)

    def test_hidden_only_between_two_poses(self):
        for level in range(3):
            vm, root = self.compare(animated(CROSSING, CLOCK), level)
            self.assertEqual(vm.random_calls, 2)
            self.assertEqual(vm.backend3d.counters["frames"], 2)
            self.assertGreater(vm.backend3d.counters["refinement_frames"], 0)
            self.assertEqual(vm.backend3d.counters["scenes"], 1)
            (display,) = tracks(root, "display")
            self.assertEqual(display.get("calcMode"), "discrete")
            states = display.get("values").split(";")
            times = list(map(float, display.get("keyTimes").split(";")))
            self.assertEqual((states[0], states[-1]), ("inline", "inline"))
            enter, leave = [
                times[i] for i, (a, b) in enumerate(pairwise(states), 1) if a != b
            ]
            self.assertAlmostEqual(enter, 0.375, delta=1 / 2048)
            self.assertAlmostEqual(leave, 0.625, delta=1 / 2048)
            (line,) = tracks(root, "d")
            self.assertEqual(line.get("calcMode", "linear"), "linear")
            self.assertEqual(line.get("values").count(";"), 1)
            self.assertNotIn("keyTimes", line.attrib)

    def test_nonuniform_clock_keeps_repeated_keys_and_side_effects(self):
        timing = "dur=1s keyTimes=$([0,.11,.11,.11000001,.7,1])"
        vm, root = self.compare(animated(CROSSING, timing), 2)
        self.assertEqual(vm.random_calls, 6)
        for attr in ("cx", "display", "d"):
            (track,) = tracks(root, attr)
            self.assertTrue(track.get("keyTimes").startswith("0;0.11;0.11;0.11000001;"))
            times = list(map(float, track.get("keyTimes").split(";")))
            self.assertEqual(times, sorted(times))
            self.assertEqual(len(times), len(track.get("values").split(";")))

    def test_stationary_line_waits_for_first_contact(self):
        _, root = self.compare(
            animated(
                """
            line -2 0 0 2 0 0 stroke=blue;
            rect -5 -1 1 2 2 fill=red transform=$(t=>"translate("+8*t+" 0 0)");
        """,
                CLOCK,
            )
        )
        track = tracks(root, "d")[-1]
        times = list(map(float, track.get("keyTimes").split(";")))
        paths = track.get("values").split(";")
        # The right edge meets the left endpoint at t=1/8, before the
        # visible segment actually splits into two at t=3/8.
        self.assertEqual(paths[0], paths[-1])
        self.assertIn((0.125, paths[0]), list(zip(times, paths)))
        self.assertTrue(any(d.count("M") == 2 for d in paths))

    def test_assembly_shares_cuts_without_freezing_separate_motion(self):
        _, root = self.compare(
            animated(
                """
            g transform=$(t=>"translate("+(4*t-2)+" 0 0)") {
                rect -1 -1 0 2 2 fill=navy;
                rect -.3 -.3 1 .6 .6 fill=yellow;
            }
            rect -.35 -2 .5 .7 4 fill=gray;
            point -3 4 0 transform=$(t=>"translate("+6*t+" 0 0)");
        """,
                CLOCK,
            )
        )
        a, b = tracks(root, "d")[:2]
        self.assertEqual(a.get("keyTimes"), b.get("keyTimes"))
        times = a.get("keyTimes").split(";")
        cuts = [i for i, (x, y) in enumerate(pairwise(times)) if x == y]
        self.assertTrue(cuts)
        self.assertEqual(b.get("calcMode", "linear"), "linear")
        values = b.get("values").split(";")
        self.assertTrue(all(values[i - 1] == values[i] for i in cuts))
        self.assertNotIn("keyTimes", tracks(root, "cx")[0].attrib)

    def test_offset_strokes_share_cuts_but_distant_macro_calls_do_not(self):
        source = animated(
            """
            function move(t) { Math.random(); return "translate("+t+" 0 0)"; }
            macro rib(y) {
                line -2 $y 0 2 $y 0 stroke=black stroke-width=3 transform=$move;
                line 2 $(y+.08) 0 -2 $(y+.08) 0 stroke=gold transform=$move;
            }
            for (const y of [0,3]) { rib(y); }
            rect -5 -.6 1 2 .61 fill=gray transform=$(t=>"translate("+8*t+" 0 0)");
        """,
            CLOCK,
        )
        for level in range(3):
            vm, root = self.compare(source, level)
            self.assertEqual(vm.random_calls, 8)
            _, base, highlight, distant, other = tracks(root, "d")
            times = base.get("keyTimes").split(";")
            self.assertEqual(times, highlight.get("keyTimes").split(";"))
            self.assertTrue(any(a == b for a, b in pairwise(times)))
            for track in (base, highlight):
                self.assertEqual(track.get("calcMode", "linear"), "linear")
                values = track.get("values").split(";")
                for i, (a, b) in enumerate(pairwise(times), 1):
                    if a == b:
                        self.assertEqual(values[i - 1], values[i - 2])
            for track in (distant, other):
                self.assertEqual(track.get("values").count(";"), 1)
                self.assertIsNone(track.get("calcMode"))

    def test_quarter_contact_survives_a_safe_parent_midpoint(self):
        source = animated("""
            g transform=$(t=>"translate("+t+" 0 0)") {
                line -1 0 0 -.2 0 0 stroke=navy;
                line -1 .15 0 -.2 .15 0 stroke=gold;
            }
            rect -3.25 -.04 1 .25 .08 fill=red transform=$(t=>"translate("+10*t+" 0 0)");
        """, CLOCK)
        _, root = self.compare(source)
        _, base, highlight = tracks(root, "d")
        self.assertEqual(base.get("keyTimes"), highlight.get("keyTimes"))
        times = list(map(float, base.get("keyTimes").split(";")))
        split = [t for t, d in zip(times, base.get("values").split(";")) if d.count("M") == 2]
        self.assertTrue(split)
        self.assertTrue(all(0.2 < t < 0.4 for t in split))

    def test_changing_occluder_with_unchanged_line_commands(self):
        # The endpoint travels to x=55 and back. All visible segments have
        # the same M/L command pair, and both authored poses read M60...L70.
        source = animated(
            """
            line -2 0 0 2 0 0 stroke=teal;
            rect -4 -1 1 4 2 fill=red transform=$(t=>"translate("+t+" 0 0)");
            rect -3 -1 2 4 2 fill=blue transform=$(t=>"translate("+-t+" 0 0)");
        """,
            CLOCK,
        )
        _, root = self.compare(source)
        line = tracks(root, "d")[-1]
        times = line.get("keyTimes").split(";")
        values = line.get("values").split(";")
        self.assertEqual(values[0], values[-1])
        self.assertIn(("0.5", "M55 50L70 50"), list(zip(times, values)))
        self.assertTrue(any(a == b for a, b in pairwise(times)))

    def test_partial_seam_and_nested_stationary_scope(self):
        # The navy edge spans y=-2..2, the gold edge only y=-1..0.
        source = animated(
            """
            function slide(t){return "translate("+t+" 0 0)";}
            g {
                rect -2 -2 0 2 4 fill=navy transform=$slide;
                g {line -1 1 .02 -.4 1 .02 stroke=orange transform=$slide;}
            }
            rect 0 -1 0 2 1 fill=gold transform=$slide;
            rect -4 -1 1 1 2 fill=gray transform=$(t=>"translate("+4*t+" 0 0)");
        """,
            CLOCK,
        )
        _, root = self.compare(source)
        navy, gold, mask, accent = tracks(root, "d")
        keys = navy.get("keyTimes")
        self.assertIsNotNone(keys)
        self.assertEqual(gold.get("keyTimes"), keys)
        self.assertEqual(accent.get("keyTimes"), keys)
        self.assertNotIn("keyTimes", mask.attrib)

    def test_rotation_uses_verified_midpoints_without_freezing(self):
        source = space("""
            !orbit 90 samples=2;
            line 2 -1 0 2 1 0 stroke=red;
            line 2.05 -1 0 2.05 1 0 stroke=blue;
        """)
        _, root = self.compare(source)
        base, trim = tracks(root, "d")
        self.assertEqual(base.get("keyTimes"), trim.get("keyTimes"))
        times = list(map(float, base.get("keyTimes").split(";")))
        self.assertIn(0.5, times)
        self.assertGreater(len(times), 3)
        self.assertNotIn("calcMode", base.attrib)
        pos = [float(d[1:].split(" ")[0]) for d in base.get("values").split(";")]
        for (a, x), (b, y) in pairwise(zip(times, pos)):
            self.assertLess(a, b)
            true_midpoint = 50 + 20 * math.cos((a + b) * math.pi / 4)
            self.assertAlmostEqual((x + y) / 2, true_midpoint, delta=0.25)

    def test_matching_paint_does_not_force_disjoint_islands_to_share_cuts(self):
        mesh = """
            mesh $([[-3,-.5,0],[-2,-.5,0],[-2,.5,0],[-3,.5,0],
                    [2,-.5,0],[3,-.5,0],[3,.5,0],[2,.5,0]])
                 $([[0,1,2,3],[4,5,6,7]]) fill=teal transform=$(t=>"translate("+t+" 0 0)");
        """
        _, root = self.compare(animated(mesh, CLOCK))
        (joined,) = tracks(root, "d")
        self.assertTrue(
            all(path.count("M") == 2 for path in joined.get("values").split(";"))
        )
        mask = 'rect -4 -1 1 1 2 fill=gray transform=$(t=>"translate("+4*t+" 0 0)");'
        _, root = self.compare(animated(mesh + mask, CLOCK))
        clipped, free, _ = tracks(root, "d")
        self.assertIn("keyTimes", clipped.attrib)
        self.assertNotIn("keyTimes", free.attrib)
        self.assertTrue(free.get("values").startswith("M70 "))

    def test_explicit_assembly_keys_keep_both_sides_of_a_jump(self):
        source = animated(
            """
            g transform=$((t,i)=>"translate("+i+" 0 0)") {
                rect -2 -1 0 2 1 fill=navy;
                line -1 -.5 .01 -.5 -.5 .01 stroke=orange;
            }
        """,
            "dur=2s keyTimes=$([0,.11,.11,.11000001,.7,1])",
        )
        _, root = self.compare(source, 2)
        for track in tracks(root, "d"):
            self.assertEqual(track.get("keyTimes"), "0;0.11;0.11;0.11000001;0.7;1")
            self.assertNotEqual(*track.get("values").split(";")[1:3])

    def test_west_lake_roof_and_trim_choose_the_same_pose(self):
        from .examples import EXAMPLES

        root = ET.parse(EXAMPLES / "west-lake.svg")
        paints = {
            "url(#lowSlate)",
            "url(#eaves)",
            "url(#hipGold)",
            "#131622",
            "#46606a",
        }
        clocks = {}
        for path in root.findall(".//{*}path"):
            paint = (
                path.get("stroke") if path.get("fill") == "none" else path.get("fill")
            )
            if paint in paints:
                for track in tracks(path, "d"):
                    if track.get("dur") == "4s":
                        clocks.setdefault(paint, set()).add(
                            (track.get("keyTimes"), track.get("calcMode", "linear"))
                        )
        self.assertEqual(set(clocks), paints)
        self.assertEqual(len(set.union(*clocks.values())), 1)

    def test_probe_cost_counted_and_enforced(self):
        src = animated(CROSSING, CLOCK)
        vm, _ = self.compare(src)
        for backend, engine in BACKENDS:
            with self.assertRaises(VelaError) as error:
                Compiler(
                    src,
                    backend=backend,
                    backend3d=engine,
                    seed=71,
                    limits=Limits(steps=vm.steps // 2),
                ).compile()
            self.assertEqual(error.exception.code, "E_BUDGET")

    def test_budget_diagnostic_references_source_interval(self):
        # Interrupt inside a projection batch, after more than two internal
        # poses. Its internal frame index would not exist in this source.
        for backend, engine in BACKENDS:
            vm = Compiler(
                animated(CROSSING, CLOCK),
                backend=backend,
                backend3d=engine,
                seed=71,
                limits=Limits(steps=2800),
            )
            with self.assertRaises(VelaError) as caught:
                vm.compile()
            error = caught.exception
            self.assertEqual(error.code, "E_BUDGET")
            self.assertEqual((error.frame, error.details["interval_end_frame"]), (0, 1))
            self.assertTrue(0 < error.details["refinement_time"] < 1)

    @unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
    def test_midframes_in_browser(self):
        from PIL import Image

        vm = Compiler(animated(CROSSING, CLOCK), seed=71, optimization=2)
        out = vm.compile()
        for t in (0.25, 0.5, 0.75):
            png, report = inspect_frames(vm, out, [t])
            self.assertFalse(report["browser_messages"])
            image = Image.open(io.BytesIO(png)).convert("RGB")
            self.assertEqual(image.getpixel((int(15 + 60 * t), 30)), (0, 0, 255))
            pixel = image.getpixel((int(10 + 80 * t), 50))
            self.assertEqual(pixel, (255, 0, 0) if t == 0.5 else (0, 0, 255))
