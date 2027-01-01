"""Occlusion is computed from the requested pose, including very short crossings."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler

from .test_dynamic3d import frames
from .test_space import space


class VisibilityAtTime(unittest.TestCase):
    def test_midpoint_occlusion(self):
        src = space("""
          rect3! -1 -1 1 2 2 fill=red;
          point3! $(-4+8*time) 0 0 r=3 fill=blue;
        """)
        program = Compiler(src).compile(target="program")
        for t, x, expected in ((0, 10, b"\x00\x00\xff\xff"),
                               (.5, 50, b"\xff\x00\x00\xff"),
                               (1, 90, b"\x00\x00\xff\xff")):
            rgba, _ = program.evaluate("frame", at=t, viewport=(100, 100))
            offset = 4 * (50 * 100 + x)
            self.assertEqual(rgba[offset:offset + 4], expected)

    def test_brief_contact_away_from_regular_frame_boundaries(self):
        src = space("""
            rect3! -.01 -1 1 .02 2 fill=red transform=$(`translate(${time-.137} 0 0)`);
            point3! 0 0 0;
        """)
        views = frames(src, .1, .125, .137, .15, .25)
        self.assertEqual([len(v.findall("{*}circle")) for v in views], [1, 1, 0, 1, 1])

    def test_stationary_line_splits_only_at_visible_obstacle(self):
        src = space("""
            line3! -3 0 0 3 0 0;
            rect3! -1 -1 $(2*time-1) 2 2 fill=red;
        """)
        for level in (0, 1, 2):
            before, after, again = frames(src, .25, .75, .25, optimization=level)
            self.assertEqual(ET.tostring(before), ET.tostring(again))
            # A continuous projected segment keeps its line geometry. Only
            # occlusion requires disjoint subpaths in the vector snapshot.
            line, = before.findall("{*}line")
            self.assertEqual([line.get(k) for k in ("x1", "y1", "x2", "y2")],
                             ["20", "50", "80", "50"])
            self.assertEqual(after.findall("{*}line"), [])
            self.assertEqual([p.get("d") for p in after.findall("{*}path")
                              if p.get("stroke") == "currentColor"],
                             ["M20 50L40 50M60 50L80 50" if level == 0 else "M20 50H40m20 0H80"])

    def test_discontinuous_occluder_switches_at_exact_stamp(self):
        src = space("""
            const z=keyframes(time,[[0,-1],[.4,-1],[.4,1],[1,1]]);
            group3! transform=$(`translate(0 0 ${z})`) {rect3! -1 -1 0 2 2 fill=gray;}
            point3! 0 0 0;
        """)
        before, cut, after = frames(src, .399999, .4, .400001)
        self.assertIsNotNone(before.find("{*}circle"))
        self.assertIsNone(cut.find("{*}circle"))
        self.assertEqual(ET.tostring(cut), ET.tostring(after))
