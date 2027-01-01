"""A revision can be observed at independent times without consuming its seed."""

import unittest
from concurrent.futures import ThreadPoolExecutor

from vela import Compiler

from .test_space import CUBE, VIEW, space


class FrameRequests(unittest.TestCase):
    def test_out_of_order_frames_preserve_randomness_and_geometry(self):
        src = space(CUBE + """
          mesh3! $V $F fill=navy contours=silhouette stroke=gold;
          ellipse3! 0 0 2 1 .5 fill=none stroke=green
            transform=$(`translate(${time} 0 0) rotateX(${45*time})`);
          point3! $(Math.random()) 1 2;
        """, VIEW + "orbit=$(360*time)")
        program = Compiler(src, seed=42).compile(target="program")

        def observe(t):
            return program.evaluate("svg", at=t)[0]

        times = (0, .375, .125, 1, .5)
        expected = {t: observe(t) for t in times}
        self.assertEqual(len(set(expected.values())), len(times))
        requests = (*reversed(times), *times)
        with ThreadPoolExecutor(max_workers=3) as pool:
            self.assertEqual(list(pool.map(observe, requests)), [expected[t] for t in requests])

    def test_instrumentation_preserves_pose(self):
        src = space(CUBE + "mesh3! $V $F fill=navy;", VIEW + "orbit=48")
        output = Compiler(src).compile()
        for hook in (dict(cancel=lambda: False), dict(on_step=lambda *_: None)):
            self.assertEqual(Compiler(src, **hook).compile(), output)
