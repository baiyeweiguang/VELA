"""Visibility probes must not change the program's execution or unrelated tracks."""

import io
import unittest
from itertools import pairwise
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError
from vela.preview import inspect_frames

from .test_dynamic3d import BACKENDS, animated, tracks
from .test_preview import AVAILABLE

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
            enter, leave = [times[i] for i, (a, b) in enumerate(pairwise(states), 1) if a != b]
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
