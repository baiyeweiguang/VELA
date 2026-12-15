"""Lighting and material tests through the public compiler and rendered SVG."""

import unittest

from vela import VelaError

from .test_dynamic3d import series
from .test_native3d import NATIVE
from .test_space import xml

WHITE = 'rect -1 -1 0 2 2 fill=#fff;'
PAIR = """mesh $([[-3,-1,0],[-1,-1,0],[-1,1,0],[-3,1,0],
                   [1,-1,0],[3,-1,0],[3,1,0],[1,1,0]])
               $([[0,1,2,3],[4,5,6,7]]) """
SUN = '{type:"directional",direction:[0,0,1]}'


def render(head, body=WHITE, *, setup=""):
    text = '!vela 0.5;svg "0 0 100 100" {' + setup + ' !space3d mode=ortho fx=10 fy=10 '
    return xml(text + head + " {" + body + "}}", backend3d="cpp", strict_svg=True)


@unittest.skipUnless(NATIVE, "3D materials require the native extension")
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
            'circle 0 0 0 1 material=$({fill:"#fff",emissive:"#102030",specular:"#fff"});',
        )
        self.assertEqual(image[0].get("fill"), "#102030")
        image = render("", 'rect 0 0 0 1 1 fill=#f00 material=$({emissive:"#210"});')
        self.assertEqual(image[0].get("fill"), "#ff1100")

    def test_sampled_light_material_and_geometry(self):
        image = render('dur=1s samples=2 lights=$(t=>[{type:"ambient",color:"#0f0",intensity:t}])')
        self.assertEqual(series(image, "fill"), [["#000000", "#008000", "#00ff00"]])
        image = render(
            'dur=1s samples=2 lights=$([{type:"point",position:[0,0,3]}])',
            'rect -1 -1 0 2 2 fill=#fff transform=$(t=>"translate("+4*t+" 0 0)");',
        )
        self.assertEqual(series(image, "fill"), [["#ffffff", "#d4d4d4", "#999999"]])
        # !light keeps its ambient fraction when the material replaces the fill.
        image = render(
            "dur=1s samples=2 light=$(t=>[0,t,1-t]) ambient=.2",
            'rect -1 -1 0 2 2 material=$({fill:"#fff"});',
        )
        self.assertEqual(series(image, "fill"), [["#ffffff", "#c3c3c3", "#333333"]])

    def test_light_callback_captures_shared_position_before_next_frame(self):
        image = render(
            "dur=1s samples=2 lights=$move",
            setup="""
                const p=[0,0,3];
                function move(t) { p[0]=4*t; return [{type:"point",position:p}]; }
            """,
        )
        self.assertEqual(series(image, "fill"), [["#ffffff", "#d4d4d4", "#999999"]])

    def test_highlight_follows_orbit_without_mesh_motion(self):
        image = render(
            f"orbit=60 samples=2 lights=$([{SUN}])",
            'rect -1 -1 0 2 2 material=$({fill:"#000",specular:"#fff",shininess:2});',
        )
        self.assertEqual(series(image, "fill"), [["#ffffff", "#eeeeee", "#bfbfbf"]])

    def test_rejected_descriptors(self):
        for head, shape in (
            ('lights=$([{type:"ambient",intensity:-1}])', WHITE),
            ('lights=$([{type:"directional",direction:[0,0,0]}])', WHITE),
            ('lights=$([{type:"point",position:[1,2,3],decay:-1}])', WHITE),
            (f'light="0 0 1" lights=$([{SUN}])', WHITE),
            ("", 'rect 0 0 0 1 1 material=$({fill:"#fffg"});'),
            ("", 'rect 0 0 0 1 1 material=$({shininess:-1});'),
            ("", PAIR + 'groups=$([0,2]) materials=$([{fill:"#222"},{fill:"#eee"}]);'),
        ):
            with self.subTest(head=head, shape=shape):
                with self.assertRaises(VelaError) as error:
                    render(head, shape)
                self.assertEqual(error.exception.code, "E_3D")
