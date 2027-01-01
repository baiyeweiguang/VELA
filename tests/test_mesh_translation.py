"""Repeated mesh instances keep their local coordinates at every requested time."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler

from .test_dynamic3d import frames
from .test_space import space

PANEL = """mesh3! $([[-.5,-.5,0],[.5,-.5,0],[.5,.5,0],[-.5,.5,0]])
    $([[0,1,2,3]]) fill=#246189;"""


class MeshMotion(unittest.TestCase):
    def test_group_translation_is_equivalent_to_per_instance_placement(self):
        grouped = space("""
          group3! transform=$(`translate(${time*time} ${time} 0)`) {
            for(const x of [-3,0,3]) {
              group3! transform=$(`translate(${x} 0 0)`) {""" + PANEL + """}
            }
          }
        """)
        individual = space("""
          for(const x of [-3,0,3]) {
            group3! transform=$(`translate(${x+time*time} ${time} 0)`) {""" + PANEL + """}
          }
        """)
        times = (0, .125, .7, 1)
        for level in (0, 1, 2):
            a = frames(grouped, *times, optimization=level)
            b = frames(individual, *times, optimization=level)
            self.assertEqual([ET.tostring(r) for r in a], [ET.tostring(r) for r in b])
            self.assertEqual(len({ET.tostring(r) for r in a}), len(times))

    def test_counterrotation_cancels_orientation_but_keeps_orbit(self):
        src = space("""
            group3! transform=$(`rotateZ(${90*time})`) {
                group3! transform=$(`translate(2 0 0) rotateZ(${-90*time})`) {""" + PANEL + """}
            }
        """)
        first, last = frames(src, 0, 1)
        for view, shift in [(first, "2 0 0"), (last, "0 2 0")]:
            target = space(f'group3! transform="translate({shift})" {{' + PANEL + "}")
            self.assertEqual(ET.tostring(view), ET.tostring(frames(target, 0)[0]))

    def test_revising_one_instance_keeps_pinned_original(self):
        src = space("""
            for(const x of [-2,2]) {
              group3! transform=$(`translate(${x} ${x>0?time:0} 0)`) {""" + PANEL + """}
            }
        """)
        original = Compiler(src).compile(target="program")
        revised = original.revise(src.replace("x>0?time", "x>0?2*time"))
        self.assertEqual(original.evaluate("svg", at=0)[0], revised.evaluate("svg", at=0)[0])
        a, b = [p.evaluate("svg", at=1)[0] for p in (original, revised)]
        self.assertNotEqual(a, b)
        self.assertEqual(original.evaluate("svg", at=1)[0], a)
