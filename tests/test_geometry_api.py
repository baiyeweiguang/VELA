"""Compile-time geometry queries, nested groups, and VM boundaries."""

import json
import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, format_source

from .test_dynamic3d import frames


def document(body):
    return 'vela! 0.3;svg! "0 0 200 100" {' + body + "}"


class GeometryAPI(unittest.TestCase):
    def render(self, source):
        vm = Compiler(source, strict_svg=True, strict_refs=True)
        out = vm.compile()
        self.assertEqual(vm.byte_count, len(out))
        self.assertEqual(compile_svg(format_source(source, compact=True)), out)
        return ET.fromstring(out)

    def test_2d_product_and_svg_attributes(self):
        root = self.render(
            document("""
            const values=[1,0,0,1,10,8];
            const move=matrix(values);
            values[4]=30;
            const turn=matrix([0,1,-1,0,0,0]);
            const m=move*turn*matrix([2,0,0,2,0,0]);
            const inv=m.inverse();
            defs! {
              pattern! id=p patternTransform=$inv;
              linearGradient! id=g gradientTransform=$(m.T().T());
            }
            g! transform=$m data-p=$(JSON.stringify(m*[3,5]))
              data-v=$((m*[3,5,0]).join())
              data-q=$((inv*(m*[3,5])).join())
              data-t=$((move.T()*[1,2,1]).join());
        """)
        )
        group = root[1]
        self.assertEqual(group.get("transform"), "matrix(0 2 -2 0 10 8)")
        self.assertEqual(json.loads(group.get("data-p")), [0, 14])
        self.assertEqual(group.get("data-v"), "-10,6,0")
        self.assertEqual(group.get("data-q"), "3,5")
        self.assertEqual(group.get("data-t"), "1,2,27")
        self.assertEqual(root[0][0].get("patternTransform"), "matrix(0 -0.5 0.5 0 -4 5)")
        self.assertEqual(root[0][1].get("gradientTransform"), group.get("transform"))

    def test_3d_normal_and_homogeneous_vector(self):
        root = self.render(
            document("""
            const m=matrix([2,0,0,0, 0,4,0,0, 0,0,1,0, 10,8,2,1]);
            const n=m.inverse().T()*[2,4,1,0];
            const p=m*[1,2,3];
            g! normal=$(n.join()) point=$(p.join()) local=$((m.inverse()*p).join())
              roundtrip=$((m.T().T()*[1,2,3,0]).join());
        """)
        )[0]
        self.assertEqual(root.get("normal"), "1,1,1,-20")
        self.assertEqual(root.get("point"), "12,16,5")
        self.assertEqual(root.get("local"), "1,2,3")
        self.assertEqual(root.get("roundtrip"), "2,8,3,0")

    def test_matrix_operators_and_ordinary_arrays(self):
        node = self.render(
            document("""
            const build=matrix, a=build([1,0,0,1,2,3]);
            let m=a;
            m*=matrix([2,0,0,3,0,0]);
            g! type=$([typeof matrix,typeof a,Array.isArray(a*[1,2]),a===m,a===a].join())
              x=$((m*[1,2])[0]+5) y=$((a*[1,2])[1]) n=$([2]*[3]);
        """)
        )[0]
        self.assertEqual(node.get("type"), "function,object,true,false,true")
        self.assertEqual([node.get(k) for k in "xyn"], ["9", "5", "6"])

    def test_static_transform_stack_and_macro(self):
        root = self.render(
            document("""
            macro probe() {
              const a=getLocalMatrix(), p=getCTM()*[1,0];
              circle! $(p[0]) $(p[1]) 1 data-a=$((a*[1,0,0])[0]);
            }
            g! transform="translate(10 5)" {
              g! transform=$([2,0,0,3,4,0]) { probe(); g! { probe(); } }
              probe();
            }
            probe();
        """)
        )
        self.assertEqual(
            [(e.get("cx"), e.get("cy"), e.get("data-a")) for e in root.iterfind(".//{*}circle")],
            [("16", "5", "2"), ("16", "5", "1"), ("11", "5", "1"), ("1", "0", "1")],
        )

    def test_matrix_api_is_compile_time_only(self):
        root = self.render(
            document("""
            g! data-type=$(typeof DOMMatrix);
            script! { characters! "const m=new DOMMatrix();"; }
        """)
        )
        self.assertEqual(root[0].get("data-type"), "undefined")
        self.assertEqual(root[1].text, "const m=new DOMMatrix();")

    def test_operator_budget_and_rounding(self):
        # A fixed dot-product order avoids version-dependent changes to sum().
        source = document("""
            const m=matrix([1e16,0,1,1,-1e16,0]);
            g! p=$((m*[1,1]).join());
        """)
        vm = Compiler(source)
        self.assertIn(b'p="0,1"', vm.compile())
        for key, used in (("steps", vm.steps), ("allocation", vm.allocated)):
            with self.subTest(key=key), self.assertRaises(VelaError) as error:
                compile_svg(source, limits=Limits(**{key: used - 1}))
            self.assertEqual(error.exception.details["budget"]["metric"], key)

    def test_current_parent_pose_at_a_jump(self):
        src = document("""
            const x=keyframes(time,[[0,0],[1,10],[1,30],[2,50]]);
            g! transform=$(translate(x,4)) {
                g! transform=$(scale(2)) {
                    const [a,b]=getCTM()*[1,2];
                    circle! $a $b 3;
                }
            }
        """)
        points = [view.find(".//{*}circle") for view in frames(src, 0, .5, 1, 1.5)]
        self.assertEqual([p.get("cx") for p in points], ["2", "7", "32", "42"])
        self.assertTrue(all(p.get("cy") == "8" for p in points))

    def test_world_point_matches_geometry(self):
        root = self.render(
            """vela! 0.3;import * as d from "std:3d";svg! "0 0 200 100" {
            const view={mode:"ortho",fx:10,fy:10};
            const pose=matrix([0,2,0,0,-2,0,0,0,0,0,2,0,2,0,0,1]);
            d.scene! camera=$view {
              d.group! options=$({transform:"translate(2 0 0) rotateZ(90) scale(2)"}) {
                d.point! $({x:1,y:0,z:0});
              }
            }
            const q=d.project(view,pose*[1,0,0]);
            circle! $(q[0]) $(q[1]) 2;
        }"""
        )
        self.assertEqual(len(root), 2)
        for node in root:
            self.assertEqual((node.get("cx"), node.get("cy")), ("120", "30"))

    def test_queries_are_lazy_and_bounded(self):
        src = document('g! transform="var(--transform)" { circle! 1 2 3; }')
        self.assertIn(b"var(--transform)", compile_svg(src))
        kinds = document("g! t=$([typeof matrix,typeof Path2D,typeof getCTM].join());")
        self.assertIn(b' t="function,function,function"', compile_svg(kinds))
        deep = document(
            'g! transform="translate(1)" {' * 600 + "g! a=$((getCTM()*[0,0])[0]);" + "}" * 600
        )
        self.assertIn(b'a="600"', compile_svg(deep))
        with self.assertRaises(VelaError) as error:
            compile_svg(deep, limits=Limits(steps=10000))
        self.assertEqual(error.exception.code, "E_BUDGET")

    def test_bad_geometry_cannot_escape_or_leak_context(self):
        for source, code in [
            ("vela! 0.3;const a=getCTM();svg!;", "E_TYPE"),
            (document("const a=new DOMMatrix();"), "E_UNSUPPORTED"),
            (document("const a=new matrix([1,0,0,1,0,0]);"), "E_UNSUPPORTED"),
            (document("const a=matrix();"), "E_TYPE"),
            (document("const a=matrix([1,0,0,1,0,0],2);"), "E_TYPE"),
            (document("const a=matrix(42);"), "E_TYPE"),
            (document("const a=matrix([1,0,0,0,1,0,0,0,1]);"), "E_TYPE"),
            (document("const a=matrix([1,0,0,1,true,0]);"), "E_TYPE"),
            (document("const a=matrix([1,0,0,1,1/0,0]);"), "E_TYPE"),
            (document("const a=getCTM().values;"), "E_UNSUPPORTED"),
            (document("const a=getCTM().multiply(getCTM());"), "E_UNSUPPORTED"),
            (document("const a=getCTM();a.a=4;"), "E_UNSUPPORTED"),
            (document("const a=getCTM().T(1);"), "E_TYPE"),
            (document("const a=getCTM().inverse(2);"), "E_TYPE"),
            (document("const a=getCTM()*[1];"), "E_TYPE"),
            (document("const a=getCTM()*[1,false];"), "E_TYPE"),
            (document("const a=getCTM()*2;"), "E_TYPE"),
            (document("const a=[1,2]*getCTM();"), "E_TYPE"),
            (document("const a=getCTM()+getCTM();"), "E_TYPE"),
            (document("const a=getCTM()*matrix([1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]);"), "E_TYPE"),
            (document("const a=matrix([1,2,2,4,1,0]).inverse();"), "E_TYPE"),
            (document("const a=matrix([1,0,0,1,-1,0]).T()*[1,0];"), "E_TYPE"),
            (document("g! transform=$(matrix([1,0,0,1,2,3]).T());"), "E_SVG_VALUE"),
            (document("const p=new Path2D()._pieces;"), "E_UNSUPPORTED"),
            (document("const p=new Path2D().getTotalLength(1);"), "E_TYPE"),
            (document("const p=new Path2D().getPointAtLength(1,2);"), "E_TYPE"),
            ('vela! 0.3;import {project} from "std:3d";svg! {const p=project({},{x:1,y:2,w:true});}', "E_TYPE"),
            (
                document("g! { g! transform=$(matrix([0,0,0,0,0,0]).inverse()); }"),
                "E_TYPE",
            ),
        ]:
            with self.subTest(source=source):
                vm = Compiler(source)
                with self.assertRaises(VelaError) as caught:
                    vm.compile()
                self.assertEqual(caught.exception.code, code)
                # A failed transform must not affect a subsequent compilation.
                self.assertIn(b'p="1,2"', compile_svg(document('g! p=$((getCTM()*[1,2]).join());')))
