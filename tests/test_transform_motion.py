"""Nested group poses belong to an observation. No generated animation callbacks."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, VelaError, compile_svg


class TransformMotion(unittest.TestCase):
    def test_linear_rotation_can_be_delivered_as_a_track(self):
        src = "vela! 0.9; duration! 2s; svg! {g! transform=$(rotate(time*90)){circle! 4 2 1;}}"
        group = ET.fromstring(compile_svg(src))[0]
        a = group.find("{*}animateTransform")
        self.assertEqual((a.get("type"), a.get("values"), a.get("dur")), ("rotate", "0;180", "2s"))

    def test_parent_composition_and_repeat_observation(self):
        src = """vela! 0.9;svg! "0 0 32 32" {
            g! id=body transform="translate(10 12)" {
                g! id=arm transform=$(rotate(time*90)) {circle! 5 0 2 id=end fill=red;}
            }
        }"""
        p = Compiler(src).compile(target="program")
        def pixel(t, x, y):
            frame = p.evaluate(at=t, viewport=(32,32))[0]
            i = (y*32+x)*4
            return frame[i:i+4]
        for t, x, y in [(0,15,12), (1,10,17), (2,5,12), (0,15,12)]:
            self.assertEqual(pixel(t,x,y),bytes([255,0,0,255]))
            self.assertEqual(pixel(t,10,12),bytes(4))

    def test_implicit_callback_is_not_an_attribute(self):
        for attr in ("$(t=>rotate(t))", "$(t=>[1,0,0,1,t,0])", "$(t=>t)"):
            with self.subTest(attr=attr), self.assertRaises(VelaError):
                compile_svg("vela! 0.9;svg! {g! transform="+attr+";}")
