"""Column-major affine inputs, animated snapshots and enclosing coordinate systems."""

import unittest

from xml.etree import ElementTree as ET

from vela import Compiler, VelaError

from .test_dynamic3d import frames
from .test_space import space

AFFINE = "1,0,0,0, .5,2,0,0, 1,0,-1,0, 1,-1,2,1"


class Affine3D(unittest.TestCase):
    def render(self, source):
        return ET.fromstring(Compiler(source, strict_svg=True).compile())

    def test_column_order_and_composition(self):
        for value in (f"$([{AFFINE}])", f'"matrix3d({AFFINE})"', f"$(matrix([{AFFINE}]))"):
            with self.subTest(value=value):
                root = self.render(space(f"point3! 1 1 1 transform={value};"))
                self.assertEqual((root[0].get("cx"), root[0].get("cy")), ("85", "40"))
        root = self.render(
            space(f"""
            group3! transform="translate(0 1 0) matrix3d({AFFINE})" {{
              point3! 1 1 0 transform="scale(2)";
              line3! 0 0 0 1 0 0 stroke-dasharray=$([1,2]);
            }}
        """)
        )
        point = root.find("{*}circle")
        self.assertEqual((point.get("cx"), point.get("cy")), ("90", "10"))
        self.assertEqual(root.find("{*}line").get("stroke-dasharray"), "1 2")
        root = self.render(space(f"const a=[{AFFINE}]; point3! 0 0 0 transform=$(a.slice()) r=$(a[12]=2);"))
        self.assertEqual((root[0].get("cx"), root[0].get("r")), ("60", "2"))
        tiny = "1e-200 0 0 0 0 1e-200 0 0 0 0 1e-200 0 1 0 0 1"
        root = self.render(space(f'point3! 0 0 0 transform="matrix3d({tiny})";'))
        self.assertEqual(root[0].get("cx"), "60")

    def test_shear_and_reflection_lighting(self):
        src = space("""

            rect3! 0 0 0 1 1 fill=#fff transform=$([1,0,2*time,0, 1,2,0,0, 0,0,1,0, 0,0,0,1]);
            rect3! 1 0 0 1 1 fill=#fff transform=$([-1,0,2*time,0, 1,2,0,0, 0,0,1,0, 0,0,0,1]);
        """, "light=$([0,0,1]) ambient=0 mode=ortho fx=10 fy=10")
        views = frames(src, 0, .5, 1)
        self.assertEqual([view[0].get("fill") for view in views], ["#ffffff", "#aaaaaa", "#686868"])
        self.assertTrue(all(view[1].get("fill") == "#000000" for view in views))

    def test_matrix_snapshot_and_inherited_pose(self):
        src = space(f"""
            const a=[{AFFINE}];
            a[12]=time;
            group3! transform=$(a.slice()) {{
              point3! 1 1 1;
              point3! 1 0 0 transform=$(matrix([1,0,0,0, 0,1,0,0, 0,0,1,0, 0,time,1,1]));
            }}
            a[12]=-3;
        """)
        views = frames(src, 0, .5, 1)
        self.assertEqual([v[0].get("cx") for v in views], ["75", "80", "85"])
        self.assertEqual([v[1].get("cx") for v in views], ["70", "77.5", "85"])
        self.assertEqual([v[1].get("cy") for v in views], ["60", "50", "40"])

    def test_texture_and_text_scopes(self):
        root = self.render(
            space("""
            const parent=matrix([1,0,0,0,0,1,0,0,0,0,1,0,1,0,2,1]);
            const local=matrix([1,0,0,0,0,1,0,0,0,0,1,0,0,0,1,1]);
            group3! transform=$parent {
              plane3! 0 0 0 1 1 texture=$(fragment {
                g! transform="translate(7 2)" {
                  text! { characters! $((getCTM()*[0,0])[0]); }
                }
              });
              text3! 0 0 1 $(String((parent*local*[0,0,0])[2])+(local*[0,0,0])[2]) transform=$local;
            }
        """)
        )
        self.assertEqual([n.text for n in root.findall(".//{*}text")], ["7", "31"])

    def test_invalid_matrices(self):
        for value in (
            "$([1,0,0,1,0,0])",
            "$(matrix([1,0,0,1,0,0]))",
            "$(matrix([1,0,0,0, 0,1,0,0, 0,0,1,0, 1,0,0,1]).T())",
            '"matrix3d(1 0 0 0)"',
            '"matrix3d(1 0 0 .01 0 1 0 0 0 0 1 0 0 0 0 1)"',
            "$([1,0,0,0, 1,0,0,0, 0,0,1,0, 1,0,0,1])",
            "$([.1,.2,.3,0, .3,.45,.1,0, .1,.2,.3,0, 0,0,0,1])",
            "$(matrix([1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,2]))",
            "$([1,0,0,0, 0,1,0,0, 0,0,1,0, 1/0,0,0,1])",
            "$([1,0,0,0, 0,1,0,0, 0,0,1,0, 1e25,0,0,1])",
        ):
            with self.subTest(value=value), self.assertRaises(VelaError) as error:
                self.render(space(f"point3! 0 0 0 transform={value};"))
            self.assertEqual(error.exception.code, "E_3D")
