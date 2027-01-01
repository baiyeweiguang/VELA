"""Vector shadow footprints, one layer per visible receiver."""

import unittest

from .spatial import LIB

from vela import VelaError

from .test_dynamic3d import frames
from .test_space import xml

GROUND = 'rect3! -4 -4 0 8 8 fill=#fff receiveShadow=true;'
CASTER = 'rect3! -1 -1 2 2 2 fill=#c00 castShadow=true;'
SUN = 'light="1 0 1"'


def render(head=SUN, body=GROUND + CASTER):
    source = 'vela! 0.9;'+LIB+'svg! "0 0 100 100" { stage! mode=ortho fx=10 fy=10 '
    return xml(source + head + " {" + body + "}}", strict_svg=True)


def shadows(image):
    return image.findall(".//{*}path[@fill-opacity='0.25']")


class PlanarShadows(unittest.TestCase):
    def test_directional_clipped_and_occluded(self):
        ground = GROUND.replace("-4 -4 0 8", "-2 -4 0 6").replace(";", " clipId=visible;")
        # The blue foreground face cuts a hole in the receiver's visibility clip.
        occluder = "rect3! -1.8 -.5 1 .4 1 fill=#00f;"
        image = render(SUN, ground + CASTER + occluder)
        shadow, = shadows(image)
        self.assertEqual(shadow.get("clip-path"), "url(#visible)")
        self.assertEqual(shadow.get("d"), "M30 40L40 40L40 60L30 60Z")
        clip = image.find(".//{*}clipPath[@id='visible']/{*}path")
        self.assertIn("32 45", clip.get("d"))
        self.assertIn("36 55", clip.get("d"))

    def test_point_light_spreads_and_stops_at_blocker(self):
        def lamp(z):
            return 'lights=$([{type:"point",position:[0,0,' + str(z) + ']}])'

        shadow, = shadows(render(lamp(4)))
        self.assertEqual(shadow.get("d"), "M30 30L70 30L70 70L30 70Z")
        for head in (lamp(2), lamp(1), lamp(-3), 'light="0 0 -1"', 'light="1 0 0"'):
            with self.subTest(head=head):
                self.assertEqual(shadows(render(head)), [])

    def test_point_light_horizon_has_bounded_projection(self):
        # A sloping caster crosses the plane through the lamp parallel to
        # the receiver. Its footprint extends exactly to the receiver edges.
        face = "polygon3! $([[.5,-1,1],[1,-1,3],[1,1,3],[.5,1,1]]) castShadow=true;"
        lamp = 'lights=$([{type:"point",position:[0,0,2]}])'
        shadow, = shadows(render(lamp, GROUND + face))
        self.assertEqual(shadow.get("d"), "M60 30L75 10L90 10L90 90L75 90L60 70Z")

    def test_dark_light_and_direction(self):
        for option in ('color:"#000"', "intensity:0"):
            lamp = 'lights=$([{type:"point",position:[0,0,4],' + option + '}])'
            self.assertEqual(shadows(render(lamp)), [])
        shadow, = shadows(render("light=$([1,0,1])"))
        self.assertEqual(shadow.get("d"), "M20 40L40 40L40 60L20 60Z")

    def test_one_paint_operation_for_overlapping_silhouettes(self):
        lamps = ('lights=$([{type:"ambient"},{type:"directional",direction:[1,0,1]},'
                 '{type:"directional",direction:[1.5,0,1]}])')
        reversed_face = "polygon3! $([[-1,1,2],[1,1,2],[1,-1,2],[-1,-1,2]]) castShadow=true;"
        image = render(lamps, GROUND + CASTER + reversed_face)
        shadow, = shadows(image)
        self.assertEqual(shadow.get("fill-rule"), "nonzero")
        self.assertEqual(shadow.get("d"),
                         "M20 40L40 40L40 60L20 60ZM10 40L30 40L30 60L10 60Z")
        self.assertEqual(len(image.findall(".//{*}clipPath")), 1)

    def test_current_light_and_moving_caster(self):
        lights = 'lights=$([{type:"directional",direction:[time,0,1]}])'
        caster = CASTER.replace(";", ' transform=$(`translate(0 ${2*time} 0)`);')
        src = 'vela! 0.9;'+LIB+'svg! "0 0 100 100" { stage! mode=ortho fx=10 fy=10 '
        roots = frames(src + lights + " {" + GROUND + caster + "}}", 0, .5, 1)
        self.assertEqual([r.find(".//{*}path[@fill-opacity]").get("d") for r in roots], [
            "M40 40L60 40L60 60L40 60Z",
            "M30 30L50 30L50 50L30 50Z",
            "M20 20L40 20L40 40L20 40Z",
        ])

    def test_receiver_selection_and_self_shadow(self):
        single = GROUND.replace(";", " castShadow=true;")
        self.assertEqual(shadows(render(SUN, single)), [])
        for head, body in [
            ("", GROUND + CASTER),
            ('lights=$([{type:"ambient"}])', GROUND + CASTER),
            (SUN, GROUND + "line3! 0 0 0 1 1 1 castShadow=true;"),
            (SUN, "circle3! 0 0 0 2 receiveShadow=true;" + CASTER),
            (SUN, GROUND.replace("true", "both") + CASTER),
        ]:
            with self.subTest(head=head, body=body), self.assertRaises(VelaError) as caught:
                render(head, body)
            self.assertEqual(caught.exception.code, "E_3D")
