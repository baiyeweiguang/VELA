"""Public API and analytical geometry checks for 3D spaces."""

from __future__ import annotations

import math
import unittest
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
from .spatial import LIB, render_source

CAMERA = "eye=$([0,0,10]) target=$([0,0,0]) "
ORTHO = "mode=ortho fx=10 fy=10 cx=50 cy=50 "
PINHOLE = "fx=100 fy=100 cx=50 cy=50 "
VIEW = CAMERA + ORTHO
SEG = "line3! -1 1 0 1 1 0;"
CUBE = """
const V=[[-1,-1,-1],[1,-1,-1],[1,1,-1],[-1,1,-1],
         [-1,-1,1],[1,-1,1],[1,1,1],[-1,1,1]];
const F=[[0,3,2,1],[4,5,6,7],[0,1,5,4],[1,2,6,5],[2,3,7,6],[3,0,4,7]];
"""


def document(body):
    return 'vela! 0.3;' + LIB + 'svg! "0 0 100 100" {' + body + "}"


def space(body, view=VIEW):
    return render_source(body, view)


def xml(program, **kw):
    return ET.fromstring(compile_svg(program, strict_refs=True, **kw))


def coords(node):
    return tuple(float(node.get(k)) for k in ("x1", "y1", "x2", "y2"))


def segment(view):
    return ('vela! 0.3;import * as d from "std:3d"; svg! "0 0 100 100" {'
            'd.scene! camera=$('+view+') {d.line! $({x1:-1,y1:1,z1:0,x2:1,y2:1,z2:0});}}')


class SpaceTests(unittest.TestCase):
    def test_flat_svg_outside_space(self):
        root = xml(document("line! 1 2 3 4; \"mesh\"! custom=tag;"))
        self.assertEqual(coords(root[0]), (1, 2, 3, 4))
        self.assertEqual(root[1].tag, f"{{{SVG}}}mesh")
        self.assertEqual(root[1].get("custom"), "tag")

    def test_inherit_and_override_independently(self):
        src = """vela! 0.3;
        import * as d from "std:3d";
        const line3=d.line({x1:-1,y1:1,z1:0,x2:1,y2:1,z2:0});
        const first={eye:[0,0,10],fx:100,fy:120,cx:50,cy:50};
        const closer={...first,eye:[0,0,5]};
        const wider={...closer,fx:200,fy:20,cx:40};
        svg! "0 0 100 100" {
            d.scene! camera=$first {emit! $line3;}
            rect! 0 0 3 4;
            d.scene! camera=$first {emit! $line3;}
            d.scene! camera=$closer {emit! $line3;}
            d.scene! camera=$wider {emit! $line3;}
            d.scene! camera=$wider {emit! $line3;}
        }"""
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
            coords(xml(segment("{}"))[0]), (41.339746, 41.339746, 58.660254, 41.339746)
        )

    def test_implicit_camera_and_lens(self):
        for canvas, cx, cy, h in [
            ('svg! "0 0 800 600"', 400, 300, 600),
            ('svg! "-80 30 800 600" width=200 height=100', 320, 330, 600),
            ("svg! width=800px height=600", 400, 300, 600),
            ("svg! width=100% height=400", 150, 200, 400),
            ("svg!", 150, 75, 150),
        ]:
            with self.subTest(canvas=canvas):
                source = ('vela! 0.3;import * as d from "std:3d";' + canvas +
                          '{ d.scene! { d.line! $({x1:0,y1:0,z1:0,x2:1,y2:1,z2:5}); } }')
                vm = Compiler(source)
                out = vm.compile()
                focal = h * math.sqrt(3) / 2
                explicit = source.replace(
                    "d.scene!", f"d.scene! camera=$({{eye:[0,0,10],fx:{focal},fy:{focal},cx:{cx},cy:{cy}}})"
                )
                self.assertEqual(out, compile_svg(explicit))
                x1, y1, x2, y2 = coords(ET.fromstring(out)[0])
                self.assertEqual((x1, y1), (cx, cy))
                self.assertAlmostEqual(x2 - cx, focal / 5, places=6)
                self.assertAlmostEqual(cy - y2, focal / 5, places=6)
                # Probe both sides of the default depth planes at 0.01 and 1e9.
                probe = source.replace(
                    "d.line! $({x1:0,y1:0,z1:0,x2:1,y2:1,z2:5});",
                    ''.join(f'd.point! $({{x:0,y:0,z:{z},fill:"{color}"}});'
                            for z,color in [(9.989,"red"),(9.991,"blue"),
                                            (-999999989,"gold"),(-999999991,"teal")]),
                )
                self.assertEqual([p.get("fill") for p in xml(probe)], ["red", "gold"])

    def test_independent_defaults_and_reset(self):
        lens = '{mode:"ortho",fx:10,fy:10,cx:50,cy:50}'
        self.assertEqual(compile_svg(segment(lens)), compile_svg(segment('{...'+lens+',eye:[0,0,10]}')))
        self.assertEqual(compile_svg(segment('{eye:[0,0,10]}')), compile_svg(segment('{}')))
        src = """vela! 0.3;
        import * as d from "std:3d";
        const edge=d.line({x1:0,y1:0,z1:0,x2:1,y2:1,z2:0});
        svg! "0 0 100 100" {
            d.scene! camera=$({eye:[0,0,5],fx:100,fy:100}) {emit! $edge;}
            d.scene! camera=$({fx:100,fy:100}) {emit! $edge;}
            d.scene! {emit! $edge;}
            d.scene! {emit! $edge;}
        }"""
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
        src = space(SEG, "eye=$([0,0,5]) near=1 cx=40 fx=50")
        self.assertEqual(coords(xml(src)[0]), (30, 32.679492, 50, 32.679492))
        self.assertEqual(compile_svg(space(SEG, "mode=ortho")), compile_svg(space(SEG, "")))
        self.assertEqual(
            compile_svg(space(SEG, "mode=ortho fx=10 fy=10")), compile_svg(space(SEG, VIEW))
        )
        self.assertEqual(
            compile_svg(space(SEG, "eye=$([1,1,10]) fx=30 fy=30 cx=50")),
            compile_svg(space(SEG, "eye=$([1,1,10]) target=$([0,0,0]) fx=30 fy=30 cx=50 cy=50")),
        )

    def test_mixed_settings_and_shapes(self):
        mixed = space(
            "line3! -1 1 ...$({z2:0,x2:1}) y2=1 z1=0; rect3! 0 0 height=1 width=1 z=0 fill=#abc;",
            "eye=$([0,0,5]) mode=ortho fx=10 cy=50 fy=10 light=$([0,0,1])",
        )
        full = space(
            SEG + "rect3! 0 0 0 1 1 fill=#abc;",
            "eye=$([0,0,5]) target=$([0,0,0]) " + ORTHO + "light=$([0,0,1])",
        )
        self.assertEqual(compile_svg(mixed), compile_svg(full))
        self.assertEqual(
            compile_svg(space(CUBE + "mesh3! $V faces=$F;")),
            compile_svg(space(CUBE + "mesh3! $V $F;")),
        )

    def test_field_errors(self):
        for body in (
            "stage! eye=$([0,0,5]) eye=$([0,0,2]) {}",
            "stage! mode=ortho mode=ortho {}",
            "line3! 0 0 y1=1;",
            "point3! 0 ...$({x:1});",
        ):
            with self.subTest(body=body), self.assertRaises(VelaError) as error:
                compile_svg(space(body, ""))
            self.assertEqual(error.exception.code, "E_DUP_ATTR")
        with self.assertRaisesRegex(VelaError, "3D parameters must be finite"):
            compile_svg(space("line3! 0 0 0 x2=1;"))

    def test_named_overrides(self):
        source = space(
            'line3! 0 0 0 1 1 1 ...$({stroke:"red"}) stroke=blue;',
            '...$({eye:[2,2,9]}) eye=$([1,2,7])',
        )
        self.assertEqual(
            compile_svg(source),
            compile_svg(space('line3! 0 0 0 1 1 1 stroke=blue;', 'eye=$([1,2,7])')),
        )

    def test_overridden_3d_styles_and_snapshots(self):
        self.assertEqual(
            compile_svg(space('const dash=[1,2]; line3! 0 0 0 1 1 1 stroke-dasharray=$(dash.slice()) '
                              'stroke-width=$((dash[0]=3)) ...$({transform:"bad"}) transform="";')),
            compile_svg(space('line3! 0 0 0 1 1 1 stroke-dasharray="1 2" stroke-width=3;')),
        )
        with self.assertRaises(VelaError) as caught:
            compile_svg(space('point3! 0 0 0 fill=$(undefined) fill=gold;'))
        self.assertEqual(caught.exception.code, "E_DUP_ATTR")
        self.assertEqual(caught.exception.offset, space("point3! 0 0 0 fill=$(undefined) fill=gold;").index("fill=gold"))

    def test_overridden_primitive_diagnostics(self):
        for primitive, culprit, code in (
            ("point3! 0 0 0 ...$({r:1})\nr=-1;", "r=-1", "E_3D"),
            ("rect3! 0 0 0 ...$({width:1})\nwidth=-1 height=1;", "width=-1", "E_3D"),
            ("circle3! 0 0 0 1 ...$({segments:5})\nsegments=1;", "segments=1", "E_3D"),
            ('polygon3! ...$({points:"0 0 0 1 1 1 2 3 1"})\npoints=bad;', "points=bad", "E_3D"),
            ("line3! 0 0 0 0 0 0 x1=1\nx1=2;", "x1=2", "E_DUP_ATTR"),
        ):
            src = space(primitive)
            with self.subTest(primitive=primitive), self.assertRaises(VelaError) as caught:
                compile_svg(src)
            self.assertEqual((caught.exception.code, caught.exception.offset), (code, src.index(culprit)))

    def test_overridden_configuration_diagnostics(self):
        for setting, culprit in (
            ('far=20 ...$({near:1}) near=$(0)', 'near=$'),
            ('up="0 1 0" ...$({eye:[0,0,10]}) eye=$( [0,0,0])', 'eye=$'),
            ('fy=40 ...$({fx:50}) fx=$(0)', 'fx=$'),
            ('light=$([1,2,3]) ...$({ambient:.5}) ambient=$(2)', 'ambient=$'),
        ):
            src = space(SEG, setting)
            with self.subTest(setting=setting), self.assertRaises(VelaError) as caught:
                compile_svg(src)
            error = caught.exception
            self.assertEqual((error.code, error.offset), ("E_3D", src.index(culprit)))

    def test_execution_order_and_isolation(self):
        src = document("""
        let view={eye:[0,0,10],fx:5,fy:5,cx:5,cy:5};
        macro draw(i) {
          view={...view,mode:"ortho",fx:10,fy:10,cx:25+i*20,cy:50};
          spatial.scene! camera=$view {
            point3! 0 0 0;
          }
        }
        spatial.scene! camera=$view {}
        for(let i=0;i<3;i++) { draw(i); }
        if(false){ view={fx:1,fy:1,cx:0,cy:0}; }
        spatial.scene! camera=$view { point3! 1 0 0; }
        """)
        self.assertEqual([p.get("cx") for p in xml(src)], ["25", "45", "65", "75"])
        self.assertEqual(compile_svg(src), compile_svg(format_source(src, True)))

    def test_context_errors(self):
        # The former ambient directives have no context in the new grammar.
        for statement in ("!camera 0 0 10;", "!intrinsic ortho;", "!orbit 90;", "!light 0 0 1;"):
            with self.subTest(statement=statement), self.assertRaises(VelaError) as caught:
                compile_svg(document(statement))
            self.assertEqual(caught.exception.code, "E_PARSE")
        for config in (
            "eye=$([0,0,10,0,0,0,1])", "mode=ortho fx=$([30,30,50,50,1])",
            "light=$([1,2])", "fx=-1", "eye=$([0,0,0])",
            "orbit=$(NaN)", "orbit=$(1/0)", "light=$([0,0,0])",
            "light=$([1,1,1]) ambient=2", "eye=$([0,0,0]) " + ORTHO,
            "eye=$([1,1,1]) up=$([1,1,1]) " + ORTHO,
            "eye=$([0,0,1]) near=4 far=3 " + ORTHO,
            CAMERA + "fx=0 fy=20 cx=30 cy=40",
        ):
            with self.subTest(config=config), self.assertRaises(VelaError) as caught:
                compile_svg(space(SEG, config))
            self.assertEqual(caught.exception.code, "E_3D")
        for body in (
            "emit! $({eye:[0,0,10]});", SEG + "emit! $({fx:10});",
            "group3! { emit! $({light:[0,0,1]}); }", "stage! {}",
            "line3! 0 0 1 1;", "path! xyz;", "circle3! 1 2 3 -1;",
            "point3! 0 0 $(1/0);", "text! 1 0 { circle!; }",
            'group3! transform="rotate(90)" {}',
        ):
            with self.subTest(body=body), self.assertRaises(VelaError) as caught:
                compile_svg(space(body))
            self.assertEqual(caught.exception.code, "E_3D")
        with self.assertRaises(VelaError) as extra:
            compile_svg(space("point3! 0 0 0 1;"))
        self.assertEqual(extra.exception.code, "E_FRAGMENT")
        # A real scene is now a Fragment and is legal inside a 2D group.
        self.assertEqual(compile_svg(document("g! {stage! " + VIEW + "{}}")), compile_svg(document("g!;")))

    def test_frustum_near_far_sides_and_points(self):
        camera = "eye=$([0,0,8]) near=1 far=10 "
        src = space(
            """
            line3! 0 0 9 .5 0 6;
            line3! 0 -1 0 0 4 -4;
            line3! -8 0 0 8 0 0;
            line3! 0 0 9 1 0 10;
            point3! 0 0 -3; point3! 0 0 9; point3! 0 0 0;
        """,
            camera + "fx=60 fy=60 cx=50 cy=50",
        )
        root = xml(src)
        self.assertEqual(len(root), 4)
        self.assertEqual(coords(root[0]), (70, 50, 65, 50))
        self.assertEqual(coords(root[1]), (50, 57.5, 50, 41))
        self.assertEqual(coords(root[2]), (0, 50, 100, 50))
        self.assertEqual(root[3].get("cx"), "50")

    def test_near_clipped_faces_have_no_synthetic_strokes(self):
        src = space(
            'polygon3! "-1 -1 0 1 -1 0 0 1 10" fill=red stroke=navy;',
            "eye=$([0,0,10]) near=5 " + ORTHO,
        )
        root = xml(src)
        self.assertEqual(root[0].get("d").count("L"), 3)
        self.assertEqual(root[1].get("d").count("L"), 3)
        self.assertNotIn("Z", root[1].get("d"))

    def test_transforms_text_and_array_snapshot(self):
        src = space("""
        const points=[[0,0,0],[1,0,0]],pen={stroke:"navy"};
        group3! transform="translate(1 2 0)" ...$pen {
          group3! transform="rotateZ(90) scale(2 1 1)" {
            polyline3! $(points.map(p=>p.slice()));
            points[1][0]=4;
          }
          text3! 0 0 0 $("A & B"+" <");
        }
        point3! 1 0 0 transform="rotateY(90) rotateX(90)" r=4;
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
        circle3! 0 0 0 1 segments=12 ...$pen;
        ellipse3! 0 0 0 2 1 segments=24 ...$pen;
        line3! x1=1 y1=1 z1=0 x2=1 y2=2 z2=0;
        polyline3! points=$([0,0,1,2,0,2]);
        """)
        root = xml(src)
        self.assertEqual([node.get("d").count("L") for node in root[:2]], [12, 24])
        self.assertEqual(coords(root[2]), (60, 40, 60, 30))
        self.assertEqual(root[3].get("d"), "M50 50L70 50")

    def test_mixed_namespace_refs_origins_and_steps(self):
        source = """vela! 0.3;""" + LIB + """
        macro mark(){line3! 0 0 0 1 1 1 stroke="url(#ink)";}
        s:svg! xmlns:s="http://www.w3.org/2000/svg" {
          stage! eye=$([0,0,10]) fx=40 fy=40 cx=30 cy=30 { mark(); mark(); }
          s:defs! { s:linearGradient! id=ink; }
        }"""
        events = []
        vm = Compiler(source, strict_refs=True, on_step=lambda e, d: events.append(e))
        out = vm.compile()
        self.assertEqual(len(ET.fromstring(out).findall(f"{{{SVG}}}line")), 2)
        calls = vm.manifest(out)["origins"][1]["calls"]
        self.assertEqual([c["name"] for c in calls], ["std:3d.scene", "mark", "line3"])
        blocks = [e for e in events if e["name"] == "std:3d.scene"]
        self.assertEqual(len(blocks), 1)
        self.assertEqual(blocks[0]["pending"], ["ink"])
        self.assertFalse(events[-1]["pending"])

    def test_3d_error_does_not_commit_partial_batch(self):
        events = []
        src = document(
            "rect! 0 0 1 1; stage! " + VIEW + "{" + SEG + "macro bad(){ mesh3! 0 0; } bad(); }"
        )
        with self.assertRaises(VelaError) as error:
            compile_svg(src, on_step=lambda e, d: events.append(e))
        self.assertEqual(error.exception.stack[0][0], "bad")
        self.assertEqual(error.exception.offset, src.index("mesh3!"))
        self.assertEqual([e["name"] for e in events if e["kind"] == "node"], ["rect"])

    def test_budget_limits(self):
        src = space("for(let i=0;i<100;i++){ " + SEG + " }", VIEW+"orbit=35")
        for limit in [
            Limits(steps=200),
            Limits(allocation=4000),
            Limits(output=100),
            Limits(nodes=2),
            Limits(string=10),
        ]:
            with self.subTest(limit=limit), self.assertRaises(VelaError) as error:
                compile_svg(src, limits=limit)
            self.assertEqual(error.exception.code, "E_BUDGET")


class PrecisionTests(unittest.TestCase):
    def test_projection_only(self):
        src = document("""
          path! "M.123456 0L10.111111 20";
          stage! mode=ortho fx=1 fy=1 cx=0 cy=0 {
            line3! 10.12345 -20 0 50 -30.00049 0 stroke-width=".12345";
            point3! 25.1249 -60.99999 0 r=1.12345;
            text3! 30.11111 -4.55555 0 "0.123456";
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
        src = render_source("line3! -.1 0 0 10 -20 0;", "mode=ortho fx=1 fy=1 cx=0 cy=0", canvas="-20 -20 100 100")
        self.assertEqual(coords(xml(src, projection_digits=0)[0]), (0, 0, 10, 20))
        self.assertNotIn(b'"-0"', compile_svg(src, projection_digits=0))

    def test_orbit_rounding_preserves_edges(self):
        src = space(CUBE + "mesh3! $V $F fill=teal stroke=black;", CAMERA + PINHOLE + "orbit=33")
        original = xml(src)
        small = xml(src, projection_digits=2)
        self.assertEqual(compile_svg(src), compile_svg(src, projection_digits=6))
        def edges(root):
            return [p.get("d").count("L") for p in root.findall(".//{*}path")]

        self.assertEqual(edges(original), edges(small))
        self.assertLess(len(ET.tostring(small)), len(ET.tostring(original)))

class SurfaceTests(unittest.TestCase):
    def test_material_error_origin(self):
        source = space("macro panel(){rect3! 0 0 0 2 2 fill=navy;} panel();", VIEW + "light=$([1,2,3])")
        with self.assertRaises(VelaError) as caught:
            compile_svg(source)
        self.assertEqual(caught.exception.origin, ("rect3", source.index("rect3!")))
        self.assertEqual(caught.exception.stack[0][0], "panel")

    def test_cube_wire_hidden_and_solid(self):
        def edges(mode):
            root = xml('vela! 0.3;import * as d from "std:3d";' + CUBE +
                       'svg! "0 0 100 100" {d.scene! camera=$({eye:[4,5,9],fx:100,fy:100,cx:50,cy:50}) {'
                       'd.mesh! $({vertices:V,faces:F,mode:"'+mode+'",stroke:"blue"});}}')
            return root[-1].get("d").count("L")

        self.assertEqual(edges("wireframe"), 12)
        self.assertEqual(edges("solid"), 9)
        self.assertEqual(edges("hidden"), 9)

    def test_invalid_mesh(self):
        for body in [
            'mesh3! "0 0 0 1 0 0 1 1 0" $([[0,1,3]]);',
            'mesh3! "0 0 0 1 0 0 1 1 0" $([[0,1,1]]);',
            'mesh3! "0 0 0 1 0 0 1 1 0" $([[0,1,-1]]);',
            'mesh3! "0 0 0 1 0 0 1 1 0" $([[0,1,1.5]]);',
            'mesh3! "0 0 0 1 0 0 2 0 0" $([[0,1,2]]);',
            'polygon3! "0 0 0 1 0 0 1 1 1 0 1 0";',
            'polygon3! "0 0 0 2 0 0 1 1 0 2 2 0 0 2 0";',
            'polygon3! "0 0 0 1 0 0 1 1 0" opacity=.5;',
            'mesh3! "0 0 0 1 0 0 1 1 0" $([[0,1,2]]) mode=unknown;',
        ]:
            with self.subTest(body=body), self.assertRaises(VelaError):
                compile_svg(space(body))

    def test_edge_visibility_independent_of_source_order(self):
        face = "rect3! -2 -1 0 4 2 fill=red;"
        for z1, z2, path in [
            (-1, -1, "M10 50L30 50M70 50L90 50"),
            (-1, 1, "M10 50L30 50M50 50L90 50"),
            (1, -1, "M10 50L50 50M70 50L90 50"),
        ]:
            line = f"line3! -4 0 {z1} 4 0 {z2} stroke=blue;"
            for body in [line + face, face + line]:
                root = xml(space(body))
                self.assertEqual(root[0].get("fill"), "red")
                self.assertEqual(root[1].get("d"), path)
        self.assertEqual(len(xml(space(face + "line3! -1 0 -1 1 0 -1; point3! 0 0 -1;"))), 1)

    def test_reciprocal_depth_and_multiple_occluders(self):
        # Line goes from (-2,0,5) to (4,0,-5), crossing z=0 at x=1 (u=60).
        src = space("rect3! -1 -1 0 3 2; line3! -2 0 5 4 0 -5;", CAMERA + PINHOLE)
        self.assertEqual(xml(src)[-1].get("d"), "M10 50L60 50M70 50L76.666667 50")
        src = space("rect3! -4 -1 0 2 2; rect3! 1 -1 0 1 2; line3! -5 0 -1 5 0 -1;")
        self.assertEqual(xml(src)[-1].get("d"), "M0 50L10 50M30 50L60 50M70 50L100 50")

    def test_lighting_ties_and_block_isolation(self):
        src = document("""
        stage! eye=$([0,0,10]) mode=ortho fx=10 fy=10 cx=50 cy=50 light=$([1,0,0]) ambient=.5 {
                   rect3! -1 -1 0 2 2 fill=#ff0000;
                   rect3! -1 -1 0 2 2 fill=#0088cc; }
        stage! mode=ortho fx=10 fy=10 cx=50 cy=50 { rect3! -1 -1 -1 2 2 fill=#0088cc; }
        """)
        self.assertEqual([p.get("fill") for p in xml(src)], ["#004466", "#0088cc"])

    def test_hidden_lines_not_painted_in_background_color(self):
        body = CUBE + "mesh3! $V $F fill=none stroke=red;"
        root = xml(space(body))
        self.assertEqual(len(root), 1)
        self.assertEqual(root[0].get("fill"), "none")
        self.assertEqual(root[0].get("d").count("L"), 4)

    def test_concave_outline_hole_and_deduplicated_edges(self):
        root = xml(
            space("""
        const V=[[-3,-3,0],[3,-3,0],[3,3,0],[-3,3,0],
                 [-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]];
        mesh3! $V $([[0,1,5,4],[1,2,6,5],[2,3,7,6],[3,0,4,7]]) fill=blue;
        line3! -4 0 -1 4 0 -1;
        """)
        )
        self.assertEqual(root[0].get("d").count("Z"), 2)
        self.assertEqual(root[1].get("d"), "M10 50L20 50M40 50L60 50M80 50L90 50")


class OrbitTests(unittest.TestCase):
    def test_orbit_accepts_an_angle(self):
        src = ('vela! 0.3;import * as d from "std:3d"; svg! "0 0 100 100" {'
               'd.scene! camera=$({eye:[0,0,10],mode:"ortho",fx:10,fy:10,orbit:90}) {'
               'd.line! $({x1:-1,y1:1,z1:0,x2:1,y2:1,z2:0});}}')
        self.assertEqual(compile_svg(src), compile_svg(src.replace("orbit:90","orbit:180/2")))

    def test_next_space_inherits_the_current_camera(self):
        src = ('vela! 0.3;import * as d from "std:3d";'
               'const view={eye:[0,0,10],mode:"ortho",fx:10,fy:10,orbit:90};'
               'svg! "0 0 100 100" {'
               'd.scene! camera=$view {d.point! $({x:1,y:0,z:0});}'
               'd.scene! camera=$view {d.point! $({x:1,y:0,z:0});}}')
        self.assertEqual([p.get("cx") for p in xml(src)], ["50", "50"])
