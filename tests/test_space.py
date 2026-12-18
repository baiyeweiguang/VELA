"""Public API and analytical geometry checks for VELA 0.3."""

from __future__ import annotations

import math
import re
import unittest
from bisect import bisect_right
from itertools import pairwise
from xml.etree import ElementTree as ET

from vela import (
    Compiler,
    Limits,
    VelaError,
    compile_svg,
    format_source,
    parse,
    serialize,
)
from vela.svg.model import SVG

CAMERA = "!camera 0 0 10 0 0 0;"
ORTHO = "!intrinsic ortho 10 10 50 50;"
PINHOLE = "!intrinsic 100 100 50 50;"
VIEW = CAMERA + ORTHO
SEG = "line -1 1 0 1 1 0;"
CUBE = """
const V=[[-1,-1,-1],[1,-1,-1],[1,1,-1],[-1,1,-1],
         [-1,-1,1],[1,-1,1],[1,1,1],[-1,1,1]];
const F=[[0,3,2,1],[4,5,6,7],[0,1,5,4],[1,2,6,5],[2,3,7,6],[3,0,4,7]];
"""


def document(body):
    return '!vela 0.3;svg "0 0 100 100" {' + body + "}"


def space(body, view=VIEW):
    return document("!space3d {" + view + body + "}")


def xml(program, **kw):
    return ET.fromstring(compile_svg(program, strict_refs=True, **kw))


def coords(node):
    return tuple(float(node.get(k)) for k in ("x1", "y1", "x2", "y2"))


def sampled_values(case, track, intervals):
    """Read the authored grid, skipping adaptive samples and taking the right side of cuts."""
    times = list(map(float, track.get("keyTimes").split(";")))
    frames = track.get("values").split(";")
    case.assertEqual(len(times), len(frames))
    case.assertEqual(times, sorted(times))
    case.assertEqual((times[0], times[-1]), (0, 1))
    result = []
    for i in range(intervals + 1):
        t = i / intervals
        # Uniform SMIL times may be rounded to six decimals.
        index = bisect_right(times, t + 5.001e-7) - 1
        case.assertAlmostEqual(times[index], t, delta=5.001e-7)
        result.append(frames[index])
    return result


def check_path_cuts(case, track):
    """Check SMIL can interpolate each positive-duration path segment."""
    case.assertEqual(track.get("calcMode", "linear"), "linear")
    times = list(map(float, track.get("keyTimes").split(";")))
    frames = track.get("values").split(";")
    moving = False
    cuts = []
    for (ta, a), (tb, b) in pairwise(zip(times, frames)):
        if ta == tb:
            cuts.append(ta)
        else:
            case.assertEqual(re.findall("[A-Za-z]", a), re.findall("[A-Za-z]", b))
            flags = r"A[^ ]+ [^ ]+ [^ ]+ ([01] [01]) "
            case.assertEqual(re.findall(flags, a), re.findall(flags, b))
            moving |= a != b
    case.assertTrue(moving)
    case.assertTrue(cuts)
    return cuts


class SpaceTests(unittest.TestCase):
    def test_flat_svg_outside_space(self):
        root = xml(document("line 1 2 3 4; mesh custom=tag;"))
        self.assertEqual(coords(root[0]), (1, 2, 3, 4))
        self.assertEqual(root[1].tag, f"{{{SVG}}}mesh")
        self.assertEqual(root[1].get("custom"), "tag")

    def test_inherit_and_override_independently(self):
        src = document("""
            !space3d {
                !intrinsic 100 120 50 50;
                !camera 0 0 10 0 0 0;
                line -1 1 0 1 1 0;
            }
            rect 0 0 3 4;
            !space3d { line -1 1 0 1 1 0; }
            !space3d { !camera 0 0 5 0 0 0; line -1 1 0 1 1 0; }
            !space3d { !intrinsic 200 20 40 50; line -1 1 0 1 1 0; }
            !space3d { line -1 1 0 1 1 0; }
        """)
        root = xml(src)
        self.assertEqual(root[1].tag, f"{{{SVG}}}rect")
        self.assertEqual(
            [coords(node) for node in root.findall("{*}line")],
            [
                (40, 38, 60, 38),
                (40, 38, 60, 38),
                (30, 26, 70, 26),
                (0, 46, 80, 46),
                (0, 46, 80, 46),
            ],
        )
        self.assertEqual(serialize(parse(src)), compile_svg(src))
        # The last block's overrides must not leak to the next compilation.
        self.assertEqual(
            coords(xml(space(SEG, ""))[0]), (41.339746, 41.339746, 58.660254, 41.339746)
        )

    def test_implicit_camera_and_lens(self):
        for canvas, cx, cy, h in [
            ('svg "0 0 800 600"', 400, 300, 600),
            ('svg "-80 30 800 600" width=200 height=100', 320, 330, 600),
            ("svg width=800px height=600", 400, 300, 600),
            ("svg width=100% height=400", 150, 200, 400),
            ("svg", 150, 75, 150),
        ]:
            with self.subTest(canvas=canvas):
                source = "!vela 0.3;" + canvas + "{ !space3d { line 0 0 0 1 1 5; } }"
                vm = Compiler(source)
                out = vm.compile()
                focal = h * math.sqrt(3) / 2
                explicit = source.replace(
                    "line ", f"{CAMERA} !intrinsic {focal} {focal} {cx} {cy}; line "
                )
                self.assertEqual(out, compile_svg(explicit))
                x1, y1, x2, y2 = coords(ET.fromstring(out)[0])
                self.assertEqual((x1, y1), (cx, cy))
                self.assertAlmostEqual(x2 - cx, focal / 5, places=6)
                self.assertAlmostEqual(cy - y2, focal / 5, places=6)
                # Probe both sides of the default depth planes at 0.01 and 1e9.
                probe = source.replace(
                    "line 0 0 0 1 1 5;",
                    "point 0 0 9.989 fill=red; point 0 0 9.991 fill=blue; "
                    "point 0 0 -999999989 fill=gold; point 0 0 -999999991 fill=teal;",
                )
                self.assertEqual([p.get("fill") for p in xml(probe)], ["red", "gold"])

    def test_independent_defaults_and_reset(self):
        self.assertEqual(compile_svg(space(SEG, ORTHO)), compile_svg(space(SEG, VIEW)))
        self.assertEqual(compile_svg(space(SEG, CAMERA)), compile_svg(space(SEG, "")))
        src = document("""
        !space3d { !camera 0 0 5; !intrinsic 100 100; line 0 0 0 1 1 0; }
        !space3d { !camera; line 0 0 0 1 1 0; }
        !space3d { !intrinsic; line 0 0 0 1 1 0; }
        !space3d { line 0 0 0 1 1 0; }
        """)
        self.assertEqual(
            [coords(n) for n in xml(src)],
            [
                (50, 50, 70, 30),
                (50, 50, 60, 40),
                (50, 50, 58.660254, 41.339746),
                (50, 50, 58.660254, 41.339746),
            ],
        )
        self.assertEqual(compile_svg(src), compile_svg(format_source(src, True)))

    def test_short_forms_and_named_overrides(self):
        src = space(SEG, "!camera ez=5 near=1; !intrinsic cx=40 fx=50;")
        self.assertEqual(coords(xml(src)[0]), (30, 32.679492, 50, 32.679492))
        self.assertEqual(compile_svg(space(SEG, "!intrinsic ortho;")), compile_svg(space(SEG, "")))
        self.assertEqual(
            compile_svg(space(SEG, "!intrinsic ortho 10 10;")), compile_svg(space(SEG, VIEW))
        )
        self.assertEqual(
            compile_svg(space(SEG, "!camera 1 1; !intrinsic 30 30 50;")),
            compile_svg(space(SEG, "!camera 1 1 10 0 0 0; !intrinsic 30 30 50 50;")),
        )

    def test_mixed_settings_and_shapes(self):
        mixed = space(
            "line -1 1 ...({z2:0,x2:1}) y2=1 z1=0; rect 0 0 height=1 width=1 z=0 fill=#abc;",
            "!camera 0 tz=0 ez=5; !intrinsic ortho 10 cy=50 fy=10; !light 0 z=1 y=0;",
        )
        full = space(
            SEG + "rect 0 0 0 1 1 fill=#abc;",
            "!camera 0 0 5 0 0 0;" + ORTHO + "!light 0 0 1;",
        )
        self.assertEqual(compile_svg(mixed), compile_svg(full))
        self.assertEqual(
            compile_svg(space(CUBE + "mesh $V faces=$F;")),
            compile_svg(space(CUBE + "mesh $V $F;")),
        )

    def test_field_errors(self):
        for body in (
            "!camera 0 0 5 ez=2;",
            "!intrinsic ortho mode=ortho;",
            "line 0 0 y1=1;",
            "point 0 ...({x:1});",
        ):
            with self.subTest(body=body), self.assertRaises(VelaError) as error:
                compile_svg(space(body, ""))
            self.assertEqual(error.exception.code, "E_DUP_ATTR")
        with self.assertRaisesRegex(VelaError, "missing required fields y2 z2"):
            compile_svg(space("line 0 0 0 x2=1;"))

    def test_named_overrides(self):
        source = space(
            'line 0 0 0 1 1 1 ...({stroke:"red"}) stroke=blue;',
            '!camera eye="2 2 9" eye="1 2 7";',
        )
        self.assertEqual(
            compile_svg(source),
            compile_svg(space('line 0 0 0 1 1 1 stroke=blue;', '!camera 1 2 7;')),
        )

    def test_overridden_3d_styles_and_snapshots(self):
        self.assertEqual(
            compile_svg(space('const dash=[1,2]; line 0 0 0 1 1 1 stroke-dasharray=$dash '
                              'stroke-width=$((dash[0]=3)) transform="bad" transform="";')),
            compile_svg(space('line 0 0 0 1 1 1 stroke-dasharray="1 2" stroke-width=3;')),
        )
        with self.assertRaises(VelaError) as caught:
            compile_svg(space('point 0 0 0 fill=$(undefined) fill=gold;'))
        self.assertEqual(caught.exception.code, "E_SVG_VALUE")

    def test_overridden_primitive_diagnostics(self):
        for primitive, culprit, code in (
            ("point 0 0 0 r=1\nr=-1;", "r=-1", "E_3D"),
            ("rect 0 0 0 width=1\nwidth=-1 height=1;", "width=-1", "E_3D"),
            ("circle 0 0 0 1 segments=5\nsegments=1;", "segments=1", "E_3D"),
            ('polygon points="0 0 0 1 1 1 2 3 1"\npoints=bad;', "points=bad", "E_3D"),
            ("line 0 0 0 0 0 0 x1=1\nx1=2;", "x1=2", "E_DUP_ATTR"),
        ):
            src = space(primitive)
            with self.subTest(primitive=primitive), self.assertRaises(VelaError) as caught:
                compile_svg(src)
            self.assertEqual((caught.exception.code, caught.exception.offset), (code, src.index(culprit)))

    def test_overridden_configuration_sample_diagnostics(self):
        for setting, culprit in (
            ('!camera far=20 near=1 near=$(t=>1-t)', 'near=$'),
            ('!camera up="0 1 0" eye="0 0 10" eye=$(t=>[0,0,1-t])', 'eye=$'),
            ('!intrinsic fy=40 fx=50 fx=$(t=>1-t)', 'fx=$'),
            ('!light 1 2 3 ambient=.5 ambient=$(t=>2*t)', 'ambient=$'),
        ):
            src = document('!timeline samples=1 { !space3d { ' + setting + '; } }')
            with self.subTest(setting=setting), self.assertRaises(VelaError) as caught:
                compile_svg(src)
            error = caught.exception
            self.assertEqual((error.code, error.offset, error.frame), ("E_3D", src.index(culprit), 1))
            self.assertEqual(error.details["attribute"], setting.split()[0])

    def test_execution_order_and_isolation(self):
        src = document("""
        macro view(i) {
          !space3d {
            !intrinsic ortho 10 10 $(25+i*20) 50;
            point 0 0 0;
          }
        }
        !space3d { !camera 0 0 10 0 0 0; !intrinsic 5 5 5 5; }
        for(let i=0;i<3;i++) { view(i); }
        if(false){ !space3d { !intrinsic 1 1 0 0; } }
        !space3d { point 1 0 0; }
        """)
        self.assertEqual([p.get("cx") for p in xml(src)], ["25", "45", "65", "75"])
        self.assertEqual(compile_svg(src), compile_svg(format_source(src, True)))

    def test_context_errors(self):
        for src in [
            document(CAMERA),
            document(ORTHO),
            document("!orbit 90;"),
            document("!light 0 0 1;"),
            space(SEG, "!camera 0 0 10 0 0 0 1;"),
            space(SEG, "!intrinsic ortho 30 30 50 50 1;"),
            space("!light 1 y=2;"),
            space("point 0 0 0 1;"),
            space(SEG, "!intrinsic fx=-1;"),
            space(SEG, "!camera ez=0;"),
            space(CAMERA),
            space(SEG + ORTHO),
            space("g { !light 0 0 1; }"),
            space("!space3d {}"),
            document("g { !space3d {" + VIEW + "} }"),
            space("line 0 0 1 1;"),
            space("path xyz;"),
            space("circle 1 2 3 -1;"),
            space("point 0 0 $(1/0);"),
            space("text 1 0 0 { circle; }"),
            space("!orbit samples=0;"),
            space("!orbit dur=-2s;"),
            space("!light 0 0 0;"),
            space("!light 1 1 1 ambient=2;"),
            space('g transform="rotate(90)" {}'),
            space("!camera 0 0 0 0 0 0;" + ORTHO, ""),
            space("!camera 1 1 1 0 0 0 up=$([1,1,1]);" + ORTHO, ""),
            space("!camera 0 0 1 0 0 0 near=4 far=3;" + ORTHO, ""),
            space(CAMERA + "!intrinsic 0 20 30 40;", ""),
        ]:
            with self.subTest(src=src), self.assertRaises(VelaError) as error:
                compile_svg(src)
            self.assertEqual(error.exception.code, "E_3D")
            self.assertGreaterEqual(error.exception.offset, 11)

    def test_frustum_near_far_sides_and_points(self):
        camera = "!camera 0 0 8 0 0 0 near=1 far=10;"
        src = space(
            """
            line 0 0 9 .5 0 6;
            line 0 -1 0 0 4 -4;
            line -8 0 0 8 0 0;
            line 0 0 9 1 0 10;
            point 0 0 -3; point 0 0 9; point 0 0 0;
        """,
            camera + "!intrinsic 60 60 50 50;",
        )
        root = xml(src)
        self.assertEqual(len(root), 4)
        self.assertEqual(coords(root[0]), (70, 50, 65, 50))
        self.assertEqual(coords(root[1]), (50, 57.5, 50, 41))
        self.assertEqual(coords(root[2]), (0, 50, 100, 50))
        self.assertEqual(root[3].get("cx"), "50")

    def test_near_clipped_faces_have_no_synthetic_strokes(self):
        src = space(
            'polygon "-1 -1 0 1 -1 0 0 1 10" fill=red stroke=navy;',
            "!camera 0 0 10 0 0 0 near=5;" + ORTHO,
        )
        root = xml(src)
        self.assertEqual(root[0].get("d").count("L"), 3)
        self.assertEqual(root[1].get("d").count("L"), 3)
        self.assertNotIn("Z", root[1].get("d"))

    def test_transforms_text_and_array_snapshot(self):
        src = space("""
        const points=[[0,0,0],[1,0,0]],pen={stroke:"navy"};
        g transform="translate(1 2 0)" ...pen {
          g transform="rotateZ(90) scale(2 1 1)" {
            polyline $points;
            points[1][0]=4;
          }
          text 0 0 0 { !text "A & B"; !text " <"; }
        }
        point 1 0 0 transform="rotateY(90) rotateX(90)" r=4;
        """)
        root = xml(src)
        self.assertEqual(root[0].get("d"), "M60 30L60 10")
        self.assertEqual(root[0].get("stroke"), "navy")
        self.assertEqual(root[1].text, "A & B <")
        self.assertEqual(root[1].get("y"), "30")
        self.assertEqual(root[2].get("cx"), "50")
        self.assertEqual(root[2].get("r"), "4")

    def test_curves_and_named_coordinates(self):
        src = space("""
        const pen={stroke:"red",fill:"none"};
        circle 0 0 0 1 segments=12 ...pen;
        ellipse 0 0 0 2 1 segments=24 ...pen;
        line x1=1 y1=1 z1=0 x2=1 y2=2 z2=0;
        polyline points=$([0,0,1,2,0,2]);
        """)
        root = xml(src)
        self.assertEqual([node.get("d").count("L") for node in root[:2]], [12, 24])
        self.assertEqual(coords(root[2]), (60, 40, 60, 30))
        self.assertEqual(root[3].get("d"), "M50 50L70 50")

    def test_mixed_namespace_refs_origins_and_steps(self):
        source = """!vela 0.3;
        macro mark(){line 0 0 0 1 1 1 stroke="url(#ink)";}
        s:svg xmlns:s="http://www.w3.org/2000/svg" {
          !space3d { !camera 0 0 10 0 0 0; !intrinsic 40 40 30 30; mark(); mark(); }
          s:defs { s:linearGradient id=ink; }
        }"""
        events = []
        vm = Compiler(source, strict_refs=True, on_step=lambda e, d: events.append(e))
        out = vm.compile()
        self.assertEqual(len(ET.fromstring(out).findall(f"{{{SVG}}}line")), 2)
        self.assertEqual(vm.manifest(out)["origins"][1]["calls"][0]["name"], "mark")
        blocks = [e for e in events if e["name"] == "!space3d"]
        self.assertEqual(len(blocks), 1)
        self.assertEqual(blocks[0]["pending"], ["ink"])
        self.assertFalse(events[-1]["pending"])

    def test_3d_error_does_not_commit_partial_batch(self):
        events = []
        src = document(
            "rect 0 0 1 1; !space3d {" + VIEW + SEG + "macro bad(){ mesh 0 0; } bad(); }"
        )
        with self.assertRaises(VelaError) as error:
            compile_svg(src, on_step=lambda e, d: events.append(e))
        self.assertEqual(error.exception.stack[0][0], "bad")
        self.assertEqual(error.exception.offset, src.index("mesh"))
        self.assertEqual([e["name"] for e in events if e["kind"] == "node"], ["rect"])

    def test_budget_limits(self):
        src = space("!orbit 360 samples=128;" + SEG)
        for limit in [
            Limits(steps=200),
            Limits(allocation=4000),
            Limits(output=100),
            Limits(nodes=2),
            Limits(string=100),
        ]:
            with self.subTest(limit=limit), self.assertRaises(VelaError) as error:
                compile_svg(src, limits=limit)
            self.assertEqual(error.exception.code, "E_BUDGET")


class PrecisionTests(unittest.TestCase):
    def test_projection_only(self):
        src = document("""
          path "M.123456 0L10.111111 20";
          !space3d {
            !intrinsic ortho 1 1 0 0;
            line 10.12345 -20 0 50 -30.00049 0 stroke-width=.12345;
            point 25.1249 -60.99999 0 r=1.12345;
            text 30.11111 -4.55555 0 { !text "0.123456"; }
          }""")
        vm = Compiler(src, projection_digits=3)
        result = vm.compile()
        self.assertEqual(vm.manifest(result)["projection_digits"], 3)
        root = ET.fromstring(result)
        self.assertEqual(root[0].get("d"), "M.123456 0L10.111111 20")
        self.assertEqual(coords(root[1]), (10.123, 20, 50, 30))
        self.assertEqual(root[1].get("stroke-width"), ".12345")
        self.assertEqual(root[2].get("cx"), "25.125")
        self.assertEqual(root[2].get("r"), "1.12345")
        self.assertEqual(root[3].text, "0.123456")
        self.assertEqual(root[3].get("y"), "4.556")

    def test_precision_validation_and_zero(self):
        for n in [-1, 7, 1.2, True, "3"]:
            with self.assertRaises(ValueError):
                compile_svg(space(SEG), projection_digits=n)
        src = '!vela 0.3; svg "-20 -20 100 100" { !space3d { !intrinsic ortho 1 1 0 0; line -.1 0 0 10 -20 0; }}'
        self.assertEqual(coords(xml(src, projection_digits=0)[0]), (0, 0, 10, 20))
        self.assertNotIn(b'"-0"', compile_svg(src, projection_digits=0))

    def test_orbit_timing_unaffected(self):
        src = space(
            "!orbit samples=12;" + CUBE + "mesh $V $F fill=teal stroke=black;", CAMERA + PINHOLE
        )
        original = xml(src)
        small = xml(src, projection_digits=2)
        self.assertEqual(compile_svg(src), compile_svg(src, projection_digits=6))

        def edges_at_samples(root):
            # Rounding the geometry may move an intermediate visibility event.
            tracks = root.findall(".//{*}animate")
            self.assertEqual(len(tracks), 2)
            return [[d.count("L") for d in sampled_values(self, t, 12)] for t in tracks]

        self.assertEqual(edges_at_samples(original), edges_at_samples(small))
        self.assertLess(len(ET.tostring(small)), len(ET.tostring(original)))


class SurfaceTests(unittest.TestCase):
    def test_material_error_origin(self):
        source = space("!light 1 2 3; macro panel(){rect 0 0 0 2 2 fill=navy;} panel();")
        with self.assertRaises(VelaError) as caught:
            compile_svg(source)
        self.assertEqual(caught.exception.origin, ("rect", source.index("rect")))
        self.assertEqual(caught.exception.stack[0][0], "panel")

    def test_cube_wire_hidden_and_solid(self):
        def edges(mode):
            root = xml(
                space(
                    CUBE + "mesh vertices=$V faces=$F mode=" + mode + " stroke=blue;",
                    "!camera 4 5 9 0 0 0;" + PINHOLE,
                )
            )
            return root[-1].get("d").count("L")

        self.assertEqual(edges("wireframe"), 12)
        self.assertEqual(edges("solid"), 9)
        self.assertEqual(edges("hidden"), 9)

    def test_invalid_mesh(self):
        for body in [
            'mesh "0 0 0 1 0 0 1 1 0" $([[0,1,3]]);',
            'mesh "0 0 0 1 0 0 1 1 0" $([[0,1,1]]);',
            'mesh "0 0 0 1 0 0 1 1 0" $([[0,1,-1]]);',
            'mesh "0 0 0 1 0 0 1 1 0" $([[0,1,1.5]]);',
            'mesh "0 0 0 1 0 0 2 0 0" $([[0,1,2]]);',
            'polygon "0 0 0 1 0 0 1 1 1 0 1 0";',
            'polygon "0 0 0 2 0 0 1 1 0 2 2 0 0 2 0";',
            'polygon "0 0 0 1 0 0 1 1 0" opacity=.5;',
            'mesh "0 0 0 1 0 0 1 1 0" $([[0,1,2]]) mode=unknown;',
        ]:
            with self.subTest(body=body), self.assertRaises(VelaError):
                compile_svg(space(body))

    def test_edge_visibility_independent_of_source_order(self):
        face = "rect -2 -1 0 4 2 fill=red;"
        for z1, z2, path in [
            (-1, -1, "M10 50L30 50M70 50L90 50"),
            (-1, 1, "M10 50L30 50M50 50L90 50"),
            (1, -1, "M10 50L50 50M70 50L90 50"),
        ]:
            line = f"line -4 0 {z1} 4 0 {z2} stroke=blue;"
            for body in [line + face, face + line]:
                root = xml(space(body))
                self.assertEqual(root[0].get("fill"), "red")
                self.assertEqual(root[1].get("d"), path)
        self.assertEqual(len(xml(space(face + "line -1 0 -1 1 0 -1; point 0 0 -1;"))), 1)

    def test_reciprocal_depth_and_multiple_occluders(self):
        # Line goes from (-2,0,5) to (4,0,-5), crossing z=0 at x=1 (u=60).
        src = space("rect -1 -1 0 3 2; line -2 0 5 4 0 -5;", CAMERA + PINHOLE)
        self.assertEqual(xml(src)[-1].get("d"), "M10 50L60 50M70 50L76.666667 50")
        src = space("rect -4 -1 0 2 2; rect 1 -1 0 1 2; line -5 0 -1 5 0 -1;")
        self.assertEqual(xml(src)[-1].get("d"), "M0 50L10 50M30 50L60 50M70 50L100 50")

    def test_lighting_ties_and_block_isolation(self):
        src = document("""
        !space3d { !camera 0 0 10 0 0 0; !intrinsic ortho 10 10 50 50;
                   !light 1 0 0 ambient=.5;
                   rect -1 -1 0 2 2 fill=#ff0000;
                   rect -1 -1 0 2 2 fill=#0088cc; }
        !space3d { rect -1 -1 -1 2 2 fill=#0088cc; }
        """)
        self.assertEqual([p.get("fill") for p in xml(src)], ["#004466", "#0088cc"])

    def test_hidden_lines_not_painted_in_background_color(self):
        body = CUBE + "mesh $V $F fill=none stroke=red;"
        root = xml(space(body))
        self.assertEqual(len(root), 1)
        self.assertEqual(root[0].get("fill"), "none")
        self.assertEqual(root[0].get("d").count("L"), 4)

    def test_concave_outline_hole_and_deduplicated_edges(self):
        root = xml(
            space("""
        const V=[[-3,-3,0],[3,-3,0],[3,3,0],[-3,3,0],
                 [-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]];
        mesh $V $([[0,1,5,4],[1,2,6,5],[2,3,7,6],[3,0,4,7]]) fill=blue;
        line -4 0 -1 4 0 -1;
        """)
        )
        self.assertEqual(root[0].get("d").count("Z"), 2)
        self.assertEqual(root[1].get("d"), "M10 50L20 50M40 50L60 50M80 50L90 50")


class OrbitTests(unittest.TestCase):
    def test_orbit_accepts_computed_seconds(self):
        scene = document("!space3d { !orbit 180 samples=4 dur=0.5; line 0 0 0 1 1 0; }")
        expected = compile_svg(scene)
        self.assertIn(b'dur="0.5"', expected)
        self.assertEqual(compile_svg(scene.replace("dur=0.5;", "dur=$(250ms*2);")), expected)

    def test_sample_once_repeat_and_inherit_initial_camera(self):
        src = document("""
        !space3d {
          !camera 0 0 10 0 0 0; !intrinsic 100 100 50 50;
          !orbit 180 samples=4 dur=500ms repeatCount=2;
          line $(Math.random()) 0 0 1 1 0;
        }
        !space3d { line -1 1 0 1 1 0; }
        """)
        vm = Compiler(src, seed=42)
        out = vm.compile()
        self.assertEqual(vm.random_calls, 1)
        self.assertEqual(out, compile_svg(format_source(src, True), seed=42))
        root = ET.fromstring(out)
        self.assertIsNone(root.find(".//{*}script"))
        self.assertEqual(coords(root[-1]), (40, 40, 60, 40))
        track = root[0][0]
        self.assertEqual(track.get("attributeName"), "d")
        self.assertIsNone(track.get("calcMode"))
        self.assertEqual(track.get("dur"), "500ms")
        self.assertEqual(track.get("repeatCount"), "2")
        values = track.get("values").split(";")
        self.assertEqual(len(values), 5)
        self.assertNotEqual(values[0], values[-1])

    def test_occlusion_recomputed_per_sample(self):
        body = CUBE + "mesh $V $F fill=none stroke=black id=box;"
        src = space("!orbit 360 samples=8;" + body)
        root = xml(src)
        self.assertEqual(len(root.findall(".//*[@id='box']")), 1)
        track = root.find(".//{*}animate")
        values = sampled_values(self, track, 8)
        cuts = check_path_cuts(self, track)
        self.assertIn(0.25, cuts)
        self.assertEqual(values[0], values[-1])
        self.assertNotEqual(values[0], values[1])
        for k, eye in [(0, "0 0 10"), (2, "10 0 0"), (4, "0 0 -10")]:
            other = xml(space(body, f"!camera {eye} 0 0 0;" + ORTHO))
            self.assertEqual(values[k], other[0][0].get("d"))
