"""Parallel native sampling must preserve the serial clock, budgets and diagnostics."""

import unittest

from vela import Compiler

from .test_dynamic3d import animated
from .test_space import CUBE, space


class FrameWorkers(unittest.TestCase):
    def compare(self, source):
        expected = None
        for jobs in (1, 4, 2):
            vm = Compiler(source, seed=42,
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

    def test_hooks_and_limits(self):
        src = space("!orbit 360 samples=48;" + CUBE + "mesh $V $F fill=navy;")
        ref = Compiler(src, jobs=1)
        output = ref.compile()
        for hook in (dict(cancel=lambda: False), dict(on_step=lambda *_: None)):
            vm = Compiler(src, jobs=4, **hook)
            self.assertEqual(vm.compile(), output)
            self.assertEqual(vm.backend3d.parallel_frames, 0)
        for jobs in (0, -1, True, 2.5, 65):
            with self.assertRaises(ValueError):
                Compiler(src, jobs=jobs)
