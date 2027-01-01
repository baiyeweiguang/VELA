"""Regressions for vector path compaction and analytical conic projection."""

import math
import unittest

from collections import Counter
from itertools import pairwise
from pathlib import Path

from vela import Limits, VelaError, compile_svg, format_source

from .test_dynamic3d import frames
from .test_space import (
    CAMERA,
    VIEW,
    ORTHO,
    PINHOLE,
    space,
    xml,
)


def edges(d):
    """Recover an undirected edge multiset, retaining all pen-up boundaries."""
    return Counter(
        tuple(sorted(edge)) for trail in d.split("M")[1:] for edge in pairwise(trail.split("L"))
    )


class PathTests(unittest.TestCase):
    def test_torus_keeps_each_visible_edge(self):
        source = (Path(__file__).resolve().parents[1] / "examples/visibility.vela").read_text()
        # An unused class disables reordering, providing independent edges.
        for mode, expected in (("hidden", 551), ("wireframe", 1152)):
            program = source.replace('mode:"hidden"', f'mode:"{mode}"')
            with self.subTest(mode=mode):
                raw = xml(
                    program.replace('"stroke-linecap":"round"', '"stroke-linecap":"round",class:"check"')
                )
                joined = xml(program)
                self.assertEqual(len(joined.findall("{*}path")), 1)
                self.assertIsNone(joined.find("{*}text"))
                path = joined.find("{*}path")
                d = path.get("d")
                self.assertEqual(d.count("L"), expected)
                self.assertEqual(edges(raw.find("{*}path").get("d")), edges(d))
                self.assertEqual(path.get("stroke-linejoin"), "round")
                self.assertLess(d.count("M"), 60)

    def test_mesh_caps_dashes_and_classes(self):
        mesh = 'mesh3! "-2 0 0 0 0 0 2 0 0 0 2 0" $([[0,1,2,3]]) mode=wireframe '
        cases = [
            ("", 3, 3),
            ("stroke-linecap=square", 3, 3),
            ("stroke-linecap=round", 1, 3),
            ('stroke-linecap=round stroke-dasharray="3 2"', 4, 4),
            ("stroke-linecap=round stroke-linejoin=bevel", 4, 4),
            ("stroke-linecap=round class=ink", 4, 4),
        ]
        for style, starts, lines in cases:
            with self.subTest(style=style):
                d = xml(space(mesh + style + ";"))[0].get("d")
                self.assertEqual((d.count("M"), d.count("L")), (starts, lines))
        src = space(mesh + "stroke-linecap=round;").replace(
            '"0 0 100 100" {', '"0 0 100 100" stroke-dasharray="3 2" {'
        )
        self.assertEqual(xml(src)[0].get("d").count("M"), 4)

    def test_mesh_never_bridges_hidden_intervals_or_unrelated_vertices(self):
        src = space("""
        rect3! -1 -3 1 2 6 fill=red;
        mesh3! "-3 -2 0 3 -2 0 3 2 0 -3 2 0" $([[0,1,2,3]]) mode=wireframe
           stroke=navy stroke-linecap=round;
        """)
        d = xml(src)[1].get("d")
        self.assertEqual(d.count("M"), 2)
        self.assertEqual(d.count("L"), 6)
        for a, b in edges(d):
            self.assertGreater((float(a.split()[0]) - 50) * (float(b.split()[0]) - 50), 0)

        # Equal projected coordinates are not sufficient to join distinct indices.
        src = space("""
        mesh3! "0 0 0 1 0 0 0 1 0 0 0 1 -1 0 1 0 -1 1"
             $([[0,1,2],[3,4,5]]) mode=wireframe stroke-linecap=round;
        """)
        self.assertEqual(xml(src)[0].get("d").count("M"), 2)

    def test_repeated_points_turns_and_backtracking(self):
        src = space("""
        polyline3! "-3 0 0 -2 0 0 -2 0 0 -1 0 0 1 0 0 0 0 0 0 1 0";
        polyline3! "0 0 0 0 0 1 0 0 2";
        polyline3! "0 0 0 1 .001 0 2 0 0";
        """)
        root = xml(src)
        self.assertEqual(len(root), 2)
        self.assertEqual(root[0].get("d"), "M20 50L60 50L50 50L50 40")
        self.assertEqual(root[1].get("d"), "M50 50L60 49.99L70 50")
        self.assertEqual(xml(src, projection_digits=1)[1].get("d"), "M50 50L70 50")

    def test_closed_seam_and_low_precision(self):
        root = xml(
            space("""
            polygon3! "-1 -1 0 0 -1 0 0 -1 0 1 -1 0 1 1 0 -1 1 0 -1 -1 0" stroke=red;
            polygon3! "2 2 0 2.01 2 0 2 2.01 0";
        """),
            projection_digits=0,
        )
        self.assertEqual(len(root), 2)
        self.assertEqual(root[0].get("d").count("L"), 3)
        self.assertTrue(root[0].get("d").endswith("Z"))
        self.assertEqual(root[1].get("d").count("L"), 4)

    def test_screen_collinearity_and_visibility(self):
        root = xml(space('polyline3! "-2 0 0 .3 0 2 2 0 0";', CAMERA + PINHOLE))
        self.assertEqual(root[0].get("d"), "M30 50L70 50")
        # A hidden middle vertex must not be removed before the depth test.
        root = xml(space('rect3! -4 -2 0 8 4; polyline3! "-2 0 1 0 0 -1 2 0 1";'))
        self.assertEqual(root[1].get("d"), "M30 50L40 50M60 50L70 50")

    def test_2d_unchanged_and_projected_vertex_identity(self):
        src = space('polyline3! "-1 0 0 0 1 1 1 0 0";', VIEW+"orbit=$(15*time)")
        for view in frames(src, .25, .5, 1):
            self.assertEqual(view[0].get("d").count("L"), 2)
        d = "M1 1L1 1L2 2L3 3"
        self.assertEqual(xml('vela! 0.3;svg! { path! "' + d + '"; }')[0].get("d"), d)


class ConicTests(unittest.TestCase):
    def test_native_primitives_orthographic_and_perspective(self):
        for lens in (ORTHO, PINHOLE):
            root = xml(
                space(
                    """
                circle3! -2 0 0 1 fill=teal;
                ellipse3! 2 0 0 1 2 fill=none stroke=gold;
            """,
                    CAMERA + lens,
                )
            )
            self.assertTrue(root[0].tag.endswith("}circle"))
            self.assertEqual((root[0].get("cx"), root[0].get("r")), ("30", "10"))
            self.assertTrue(root[1].tag.endswith("}ellipse"))
            self.assertEqual((root[1].get("rx"), root[1].get("ry")), ("10", "20"))
            self.assertNotIn("transform", root[1].attrib)
        circle = xml(space("circle3! 0 0 5 1;", CAMERA + PINHOLE))[0]
        self.assertEqual(circle.get("r"), "20")

    def test_rotated_transformed_ellipse_matches_pinhole_points(self):
        # Independent point formula, including a reflection, nonuniform scale,
        # off-axis translation, unequal focal lengths and a tilted ellipse.
        for ortho in (False, True):
            intrinsic = "mode=ortho fx=9 fy=12 cx=46 cy=52" if ortho else "fx=90 fy=120 cx=46 cy=52"
            src = space(
                """
                group3! transform="translate(.6 -.4 .5) rotateZ(32) rotateY(52)" {
                    ellipse3! 0 0 0 2 .9 transform="scale(-1.4 .8 1)" fill=teal;
                }
            """,
                CAMERA + intrinsic,
            )
            node = xml(src)[0]
            self.assertTrue(node.tag.endswith("}ellipse"))
            cx, cy, rx, ry = (float(node.get(k)) for k in ("cx", "cy", "rx", "ry"))
            degrees, ox, oy = map(float, node.get("transform")[7:-1].split())
            self.assertEqual((ox, oy), (cx, cy))
            a, b, theta = map(math.radians, (32, 52, degrees))
            for i in range(257):
                t = i * math.tau / 257
                x, y = -2.8 * math.cos(t), 0.72 * math.sin(t)
                depth = 9.5 + math.sin(b) * x
                x *= math.cos(b)
                u = 0.6 + math.cos(a) * x - math.sin(a) * y
                v = -0.4 + math.sin(a) * x + math.cos(a) * y
                k = 1 if ortho else 10 / depth
                dx, dy = 46 + 9 * u * k - cx, 52 - 12 * v * k - cy
                s = (dx * math.cos(theta) + dy * math.sin(theta)) / rx
                t = (dy * math.cos(theta) - dx * math.sin(theta)) / ry
                self.assertAlmostEqual(s * s + t * t, 1, delta=5e-7)
            self.assertEqual(compile_svg(src), compile_svg(format_source(src, True)))

    def test_tilted_circle_has_shifted_center_and_lighting(self):
        src = space(
            'circle3! 0 0 0 2 fill=#ffffff transform="rotateX(60)";',
            CAMERA + PINHOLE + "light=$([0,0,1]) ambient=0",
        )
        node = xml(src)[0]
        self.assertEqual(node.get("fill"), "#808080")
        self.assertAlmostEqual(float(node.get("cy")), 50 - 100 * math.sqrt(3) / 97, places=6)
        self.assertAlmostEqual(float(node.get("rx")), 200 / math.sqrt(97), places=6)
        self.assertAlmostEqual(float(node.get("ry")), 1000 / 97, places=6)

    def test_projection_precision_paint_and_origin(self):
        node = xml(
            space("ellipse3! .12345 0 0 1.23456 .45678 fill=red id=a;"),
            projection_digits=2,
        )[0]
        self.assertEqual(node.get("id"), "a")
        self.assertEqual(node[0].get("rx"), "12.35")
        self.assertEqual(node[0].get("ry"), "4.57")
        src = space('circle3! 0 0 0 2 fill="url(#ink)";').replace(
            "stage!", "defs! { linearGradient! id=ink; } stage!"
        )
        d = xml(src)[-1].get("d")
        self.assertTrue(d.endswith("Z"))
        self.assertEqual(d.count("A"), 3)

    def test_clip_and_partial_occlusion_are_arcs(self):
        # The right arc crosses the parameter seam. There are two arcs, not three.
        body = "circle3! 0 0 0 2 fill=none stroke=gold;"
        screen = "rect3! -1 -3 1 2 6 fill=navy;"
        for program in (body + screen, screen + body):
            d = xml(space(program))[-1].get("d")
            self.assertEqual(d.count("M"), 2)
            self.assertEqual(d.count("A"), 2)
            self.assertNotIn("L", d)
            self.assertNotIn("Z", d)
            self.assertIn("M60 67.320508", d)
            self.assertIn("M40 32.679492", d)
        self.assertEqual(len(xml(space("rect3! -3 -3 1 6 6;" + body))), 1)
        self.assertTrue(xml(space("rect3! -3 -3 0 6 6;" + body))[-1].tag.endswith("}circle"))
        d = xml(space("circle3! 4 0 0 2 fill=none stroke=gold;"))[0].get("d")
        self.assertTrue(d.startswith("M100 "))
        self.assertTrue(d.endswith("100 67.320508"))
        self.assertNotIn("Z", d)

    def test_depth_crossing_and_near_clipping(self):
        curve = 'circle3! 0 0 0 2 fill=none stroke=gold transform="rotateX(30)";'
        for lens in (ORTHO, PINHOLE):
            d = xml(space("rect3! -3 -3 0 6 6;" + curve, CAMERA + lens))[-1].get("d")
            self.assertTrue(d.startswith("M70 50A"))
            self.assertTrue(d.endswith("30 50"))
            self.assertNotIn("L", d)
            d = xml(space(curve, "near=10 " + lens))[0].get("d")
            self.assertTrue(d.startswith("M30 50A"))
            self.assertTrue(d.endswith("70 50"))

    def test_fallback_preserves_explicit_segments_and_occlusion(self):
        for attrs, n in [
            ("segments=12", 12),
            ("segments=64", 64),
            ('stroke-dasharray="1 2"', 64),
        ]:
            src = space(f"circle3! 0 0 0 2 fill=none stroke=navy {attrs};")
            self.assertEqual(xml(src)[0].get("d").count("L"), n)
        for body in ["circle3! 0 0 0 2; line3! -4 0 -1 4 0 -1;", "circle3! 4 0 0 2;"]:
            root = xml(space(body))
            self.assertIn("L", root[0].get("d"))
        self.assertEqual(
            xml(space("circle3! 0 0 0 2; line3! -4 0 -1 4 0 -1;"))[1].get("d"),
            "M10 50L30 50M70 50L90 50",
        )
        for transform in ("rotateY(90)", "translate(0 0 10) rotateX(70)"):
            out = compile_svg(
                space(
                    f'ellipse3! 0 0 0 2 1 fill=none stroke=black transform="{transform}";',
                    CAMERA + PINHOLE,
                )
            )
            self.assertNotRegex(out, rb"nan|inf|A[0-9]")
        with self.assertRaises(VelaError):
            xml(space("ellipse3! 0 0 0 0 1;"))

    def test_visibility_and_budget(self):
        src = space("rect3! -1 -3 1 2 6; circle3! 0 0 0 2 fill=none stroke=red;", VIEW+"orbit=$(360*time)")
        first, side, end = frames(src, 0, .25, 1)
        self.assertEqual(first[-1].get("d"), end[-1].get("d"))
        self.assertRegex(first[-1].get("d"), r"[AC].*M.*[AC]")
        self.assertIn("L", side[-1].get("d"))
        with self.assertRaises(VelaError) as caught:
            compile_svg(src.replace("$(360*time)", "0"), limits=Limits(output=150))
        self.assertEqual(caught.exception.code, "E_BUDGET")
