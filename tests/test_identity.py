"""Observe placement keys without changing child data or exported attributes."""
from pathlib import Path
import unittest
import xml.etree.ElementTree as ET

from vela import Compiler, compile_svg, format_source


class IdentityTests(unittest.TestCase):
    def test_placement_order(self):
        src = (Path(__file__).resolve().parents[1] / "examples/identity/placements.vela").read_text()
        for code in (src, format_source(src, True)):
            for level in range(3):
                with self.subTest(level=level):
                    data = compile_svg(code, optimization=level)
                    self.assertNotIn(b"key=", data)
                    doc = ET.fromstring(data)
                    tracks = doc.findall(".//{*}animate")
                    self.assertTrue(tracks)
                    self.assertEqual({a.get("attributeName") for a in tracks}, {"display"})
                    program = Compiler(code, optimization=level).compile(target="program")
                    for t, order in ((3, [108, 64]), (0, [64, 108]), (3, [108, 64])):
                        frame, _ = program.evaluate("svg", at=t)
                        self.assertEqual([int(c.get("cx")) for c in ET.fromstring(frame)], order)
