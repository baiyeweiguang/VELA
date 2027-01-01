"""Observe the same immutable 3D program at arbitrary times."""

import unittest

from xml.etree import ElementTree as ET

from vela import Compiler, VelaError, compile_svg, format_source

from .test_space import CUBE, ORTHO, VIEW, document, space


def frames(source, *times, **options):
    program = Compiler(source, **options).compile(target="program")
    roots = []
    for t in times:
        root = ET.fromstring(program.evaluate("svg", at=t)[0])
        # A frame export wraps the canvas in a viewport group.
        if len(root) == 1 and root[0].tag.endswith("}g") and not root[0].attrib:
            root = root[0]
        roots.append(root)
    return roots


class Dynamic(unittest.TestCase):
    def test_nested_poses_have_no_incremental_drift(self):
        src = space("""
            group3! transform=$(`translate(${2*time} 0 0)`) {
                point3! 1 0 0;
                group3! transform=$(`rotateZ(${90*time})`) { point3! 1 0 0; }
            }
        """)
        for program in (src, format_source(src, compact=True)):
            first, mid, last, again = frames(program, 0, .5, 1, 0)
            self.assertEqual(ET.tostring(first), ET.tostring(again))
            self.assertEqual([point.get("cx") for point in first], ["60", "60"])
            self.assertEqual(mid[0].get("cx"), "70")
            self.assertEqual([p.get("cx") for p in last], ["80", "70"])
            self.assertEqual(last[1].get("cy"), "40")

    def test_orbit_changes_only_viewpoint(self):
        src = space("point3! 1 $time 0;", VIEW+"orbit=$(360*time)")
        a, b, c = frames(src, 0, .5, 1)
        self.assertEqual([p[0].get("cx") for p in (a, b, c)], ["60", "40", "60"])
        self.assertEqual([p[0].get("cy") for p in (a, b, c)], ["50", "45", "40"])

    def test_live_camera_and_intrinsics_follow_current_observation(self):
        src = document("""
            const view={eye:[time,0,10],target:[time,0,0],mode:"ortho",fx:10+time,fy:10,cx:50,cy:50};
            spatial.scene! camera=$view {
                point3! 0 0 0;
            }
            spatial.scene! camera=$view {point3! 0 0 0;}
        """)
        a, b = frames(src, 0, 2)
        self.assertEqual([p.get("cx") for p in a], ["50", "50"])
        self.assertEqual([p.get("cx") for p in b], ["26", "26"])

    def test_clip_boundary_includes_exact_plane(self):
        src = space("point3! 0 0 $(9+time);", "eye=$([0,0,10]) near=1 " + ORTHO)
        before, boundary, after = frames(src, -.01, 0, .01)
        self.assertEqual([len(r) for r in (before, boundary, after)], [1, 1, 0])

    def test_repeated_time_keeps_right_side_of_jump(self):
        src = space("""
            const x=keyframes(time,[[0,0],[.5,0],[.5,1],[1,1]]);
            point3! $x 0 0;
        """)
        self.assertEqual([r[0].get("cx") for r in frames(src, .499, .5, .501)], ["50", "60", "60"])

    def test_orbit_shorthand_matches_explicit_angle(self):
        body = CUBE + "mesh3! $V $F fill=navy stroke=white;"
        inline = space(body, VIEW + "orbit=$(360*time)")
        directive = document('spatial.scene! camera=$({mode:"ortho",fx:10,fy:10,cx:50,cy:50,orbit:360*time}) {' + body + "}")
        for a, b in zip(frames(inline, 0, .2, .7), frames(directive, 0, .2, .7), strict=True):
            self.assertEqual(ET.tostring(a), ET.tostring(b))

    def test_configuration_requires_values(self):
        for body in (
            'eye=$(t=>[0,0,10])',
            'light=$(t=>[1,0,1])',
            'fx=$(t=>10)',
            'orbit=$(t=>t*90)',
            'point3! 0 0 0 transform=$(t=>"rotateY(30)");',
        ):
            with self.subTest(body=body), self.assertRaises(VelaError):
                compile_svg(space(body, "") if body.startswith("point3!") else space("point3! 0 0 0;", body))
