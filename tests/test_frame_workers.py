"""Parallel native sampling must preserve the serial clock, budgets and diagnostics."""

import importlib.util
import unittest
from dataclasses import asdict

from vela import Compiler, Limits

from .test_dynamic3d import animated
from .test_space import CUBE, space


@unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "optional native extension")
class FrameWorkers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import _vela_native3d as native

        if not hasattr(native, "FramePool"):
            raise unittest.SkipTest("older native extension")
        cls.native = native

    def compare(self, source):
        expected = None
        for jobs in (1, 4, 2):
            vm = Compiler(source, backend3d="cpp", profile3d=True, seed=42,
                          strict_svg=True, strict_refs=True, jobs=jobs)
            svg = vm.compile()
            info = vm.manifest(svg)
            frames = info["backend3d"]["parallel_frames"]
            self.assertEqual(frames > 0, jobs > 1)
            actual = (svg, info["budget_used"], info["random_position"],
                      info["backend3d"]["counters"], info["origins"])
            if expected is None:
                expected = actual
            self.assertEqual(actual, expected)
            self.assertIsNone(vm.backend3d.pool)
        return info

    def test_closed_orbit_and_adaptive_batches(self):
        src = space("!orbit 360 samples=48;" + CUBE +
                    "mesh $V $F fill=navy contours=silhouette stroke=gold;")
        info = self.compare(src)["backend3d"]
        self.assertEqual(info["counters"]["frames"], 48)
        self.assertGreater(info["parallel_frames"], 48)  # includes refinement

    def test_independent_dynamic_vertices_and_ovals(self):
        self.compare(animated(CUBE + """
          !camera eye=$(t=>[t,1,10]);
          mesh $V $F fill=navy contours=silhouette stroke=gold clipId=box
            transform=$(t=>"rotateY("+180*t+")");
          ellipse 0 0 0 1 .5 fill=none stroke=green
            transform=$(t=>"translate("+t+" 0 0) rotateX("+45*t+")");
          point 1 1 1 transform=$(t=>{Math.random();return "scale(1)";});
        """, "dur=1s keyTimes=$(Array.from({length:49},(_,i)=>(i/48)**2))"))

    def test_late_lazy_polygon_and_failing_frame(self):
        # The circle is analytic at the start, then needs its polygon for
        # occlusion. A second failure later must never mask the earlier one.
        n = 128
        camera = ((0, 0, 10), (0, 0, 0), (0, 1, 0), .01, 1e9)
        cameras = [camera] * (n + 1)
        scene = {
            "camera": camera, "lens": (10, 10, 50, 50, True), "viewport": None,
            "paints": 1, "orbit": (180, [180 * i / n for i in range(1, n + 1)]),
            "shapes": [
                ["circle", [], [(list(range(64)), 0)], [],
                 ((0, 0, 0), (1, 0, 0), (0, 1, 0)), True, False, False],
                ["mesh", [(2, -1, 0), (3, -1, 0), (3, 1, 0), (2, 1, 0)],
                 [((0, 1, 2, 3), 0)], [], None, False, False, False],
            ],
        }
        scene["shapes"].extend([
            ["line", [(i, 2, 0), (i, 3, 0)], [], [(0, 1)], None, True, False, False]
            for i in range(-16, 16)
        ])
        scene["motion"] = (cameras, None, [], [None] * len(scene["shapes"]))
        pool = self.native.FramePool(4)

        def compare(**limits):
            state = {"steps": 11, "allocated": 31, "limits": asdict(Limits(**limits))}
            serial = self.native.render_scene(scene, {"projection_digits": 4}, state)
            other = self.native.render_scene(scene, {"projection_digits": 4, "pool": pool}, state)
            for field in ("frames", "frame_refs", "error", "budget", "counters"):
                self.assertEqual(serial.get(field), other.get(field), field)
            return other

        ok = compare()
        self.assertGreater(ok["parallel_frames"], 0)
        costs = ok["counters"]
        for key, value in (("steps", costs["steps"]), ("allocation", costs["allocated"])):
            failure = compare(**{key: value * 2 // 3})
            self.assertEqual(failure["budget"][0], key)
            self.assertGreater(failure["error"][2], 0)
        for i in (82, 87):
            cameras[i] = (camera[1], *camera[1:])
        self.assertEqual(compare()["error"][2], 82)

    def test_hooks_and_limits(self):
        src = space("!orbit 360 samples=48;" + CUBE + "mesh $V $F fill=navy;")
        ref = Compiler(src, backend3d="cpp", jobs=1)
        output = ref.compile()
        for hook in (dict(cancel=lambda: False), dict(on_step=lambda *_: None)):
            vm = Compiler(src, backend3d="cpp", jobs=4, profile3d=True, **hook)
            self.assertEqual(vm.compile(), output)
            self.assertEqual(vm.backend3d.parallel_frames, 0)
        for jobs in (0, -1, True, 2.5, 65):
            with self.assertRaises(ValueError):
                Compiler(src, jobs=jobs)
