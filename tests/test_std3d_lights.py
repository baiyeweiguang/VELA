"""Lighting and material tests through the public compiler and rendered SVG."""

import unittest

from .spatial import LIB

from vela import VelaError

from .test_dynamic3d import frames
from .test_space import xml

WHITE = 'rect3! -1 -1 0 2 2 fill=#fff;'
PAIR = """mesh3! $([[-3,-1,0],[-1,-1,0],[-1,1,0],[-3,1,0],
                   [1,-1,0],[3,-1,0],[3,1,0],[1,1,0]])
               $([[0,1,2,3],[4,5,6,7]]) """
SUN = '{type:"directional",direction:[0,0,1]}'


def render(head, body=WHITE, *, setup=""):
    text = 'vela! 0.9;'+LIB+'svg! "0 0 100 100" {' + setup + ' stage! mode=ortho fx=10 fy=10 '
    return xml(text + head + " {" + body + "}}", strict_svg=True)


class SurfaceLightingTests(unittest.TestCase):
    def test_color_mix_and_point_decay(self):
        image = render("""lights=$([
            {type:"ambient",color:"#f00",intensity:.5},
            {type:"directional",direction:[0,0,3],color:"#00ff00"},
            {type:"point",position:[0,0,2],color:"#00f",decay:2}
        ])""")
        self.assertEqual(image[0].get("fill"), "#80ff40")

    def test_shared_normals_and_different_face_centers(self):
        image = render('lights=$([{type:"point",position:[-2,0,3]}])', PAIR + "fill=#fff;")
        self.assertCountEqual([face.get("fill") for face in image], ["#ffffff", "#999999"])

    def test_group_assignment_by_face_order(self):
        image = render(
            f"lights=$([{SUN}])",
            PAIR + 'groups=$([1,0]) materials=$([{fill:"#f00"},{fill:"#00f"}]);',
        )
        self.assertEqual(len(image), 2)
        fills = {p.get("fill"): p.get("d") for p in image}
        self.assertIn("20 ", fills["#0000ff"])
        self.assertIn("80 ", fills["#ff0000"])

    def test_emission_and_back_light(self):
        image = render(
            'lights=$([{type:"directional",direction:[0,0,-1]}])',
            'circle3! 0 0 0 1 material=$({fill:"#fff",emissive:"#102030",specular:"#fff"});',
        )
        self.assertEqual(image[0].get("fill"), "#102030")
        image = render("", 'rect3! 0 0 0 1 1 fill=#f00 material=$({emissive:"#210"});')
        self.assertEqual(image[0].get("fill"), "#ff1100")

    def test_current_light_material_and_geometry(self):
        for head, body, expected in (
            ('lights=$([{type:"ambient",color:"#0f0",intensity:time}])',
             WHITE, ["#000000", "#008000", "#00ff00"]),
            ('lights=$([{type:"point",position:[0,0,3]}])',
             'rect3! -1 -1 0 2 2 fill=#fff transform=$(`translate(${4*time} 0 0)`);',
             ["#ffffff", "#d4d4d4", "#999999"]),
            ('lights=$([{type:"point",position:[4*time,0,3]}])',
             WHITE, ["#ffffff", "#d4d4d4", "#999999"]),
            ("light=$([0,time,1-time]) ambient=.2",
             'rect3! -1 -1 0 2 2 material=$({fill:"#fff"});', ["#ffffff", "#c3c3c3", "#333333"]),
            (f"orbit=$(60*time) lights=$([{SUN}])",
             'rect3! -1 -1 0 2 2 material=$({fill:"#000",specular:"#fff",shininess:2});',
             ["#ffffff", "#eeeeee", "#bfbfbf"]),
        ):
            with self.subTest(head=head):
                src = 'vela! 0.9;'+LIB+'svg! "0 0 100 100" { stage! mode=ortho fx=10 fy=10 '
                snapshots = frames(src + head + " {" + body + "}}", 0, .5, 1)
                self.assertEqual([r[0].get("fill") for r in snapshots], expected)
    def test_rejected_descriptors(self):
        for head, shape in (
            ('lights=$([{type:"ambient",intensity:-1}])', WHITE),
            ('lights=$([{type:"directional",direction:[0,0,0]}])', WHITE),
            ('lights=$([{type:"point",position:[1,2,3],decay:-1}])', WHITE),
            (f'light="0 0 1" lights=$([{SUN}])', WHITE),
            ("", 'rect3! 0 0 0 1 1 material=$({fill:"#fffg"});'),
            ("", 'rect3! 0 0 0 1 1 material=$({shininess:-1});'),
            ("", PAIR + 'groups=$([0,2]) materials=$([{fill:"#222"},{fill:"#eee"}]);'),
        ):
            with self.subTest(head=head, shape=shape):
                with self.assertRaises(VelaError) as error:
                    render(head, shape)
                self.assertEqual(error.exception.code, "E_3D")
