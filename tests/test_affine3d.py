"""Column-major affine inputs, animated snapshots and enclosing coordinate systems."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, VelaError

from .test_dynamic3d import BACKENDS, animated, series
from .test_space import document, space

AFFINE = "1,0,0,0, .5,2,0,0, 1,0,-1,0, 1,-1,2,1"


class Affine3D(unittest.TestCase):
    def render(self, source):
        reference = None
        for vm, engine in BACKENDS:
            compiler = Compiler(source, backend=vm, backend3d=engine, strict_svg=True)
            svg = compiler.compile()
            result = svg, compiler.steps, compiler.allocated, compiler.backend3d.counters
            if reference is not None:
                self.assertEqual(result, reference)
            reference = result
        return ET.fromstring(svg)

    def test_column_order_and_composition(self):
        for value in (f"$([{AFFINE}])", f'"matrix3d({AFFINE})"', f"$(matrix([{AFFINE}]))"):
            with self.subTest(value=value):
                root = self.render(space(f"point 1 1 1 transform={value};"))
                self.assertEqual((root[0].get("cx"), root[0].get("cy")), ("85", "40"))
        root = self.render(
            space(f"""
            g transform="translate(0 1 0) matrix3d({AFFINE})" {{
              point 1 1 0 transform="scale(2)";
              line 0 0 0 1 0 0 stroke-dasharray=$([1,2]);
            }}
        """)
        )
        point = root.find("{*}circle")
        self.assertEqual((point.get("cx"), point.get("cy")), ("90", "10"))
        self.assertEqual(root.find("{*}line").get("stroke-dasharray"), "1 2")
        root = self.render(space(f"const a=[{AFFINE}]; point 0 0 0 transform=$a r=$(a[12]=2);"))
        self.assertEqual((root[0].get("cx"), root[0].get("r")), ("60", "2"))
        tiny = "1e-200 0 0 0 0 1e-200 0 0 0 0 1e-200 0 1 0 0 1"
        root = self.render(space(f'point 0 0 0 transform="matrix3d({tiny})";'))
        self.assertEqual(root[0].get("cx"), "60")

    def test_shear_and_reflection_lighting(self):
        root = self.render(
            animated("""
              !light 0 0 1 ambient=0;
              rect 0 0 0 1 1 fill=#fff transform=$(t=>[1,0,2*t,0, 1,2,0,0, 0,0,1,0, 0,0,0,1]);
              rect 1 0 0 1 1 fill=#fff transform=$(t=>[-1,0,2*t,0, 1,2,0,0, 0,0,1,0, 0,0,0,1]);
            """)
        )
        # The first face normal is proportional to (-2t, t, 1).
        self.assertEqual(series(root, "fill"), [["#ffffff", "#aaaaaa", "#686868"]])
        self.assertEqual(root[1].get("fill"), "#000000")

    def test_sampled_matrix_snapshot_and_inherited_pose(self):
        root = self.render(
            animated(f"""
            const a=[{AFFINE}];
            function move(t) {{ a[12]=t; return a; }}
            g transform=$move {{
              point 1 1 1;
              point 1 0 0 transform=$(t=>matrix([1,0,0,0, 0,1,0,0, 0,0,1,0, 0,t,1,1]));
            }}
            a[12]=-3;
        """)
        )
        self.assertEqual(series(root, "cx"), [["75", "80", "85"], ["70", "77.5", "85"]])
        self.assertEqual(series(root, "cy"), [["60", "50", "40"]])

    def test_shear_visibility_probes_use_only_frozen_matrices(self):
        root = self.render(
            document("""
           let calls=0;
           !timeline dur=1s samples=1 { !space3d {
             !intrinsic ortho 10 10;
             rect -1 -1 1 2 2 fill=red;
             point 0 0 0 transform=$((t,i)=>{
               calls++;
               return [1,0,0,0, t,2,0,0, 0,0,-1,0, 8*t-4,0,0,1];
             });
           }}
           text { !text $calls; }
        """)
        )
        self.assertEqual(root[-1].text, "2")
        (states,) = series(root, "display")
        self.assertIn("none", states)
        self.assertEqual((states[0], states[-1]), ("inline", "inline"))

    def test_matrix_queries_follow_enclosing_sample(self):
        root = self.render(
            document("""
          const seen=[];
          function child() {
            seen.push((getLocalMatrix()*[0,0,0])[0], (getCTM()*[0,0,0])[0], (getCTM()*[0,0,0])[2]);
            return getCTM().inverse();
          }
          !timeline dur=1s samples=2 { !space3d {
            !intrinsic ortho 10 10;
            g transform="scale(2 1 3)" {
              g transform=$(t=>matrix([1,0,0,0, 0,1,0,0, 0,0,1,0, 1+t,0,1,1])) {
                point 1 0 0 transform=$child;
                seen.push((getCTM()*[0,0,0])[0]);
                g { seen.push((getLocalMatrix()*[0,0,0])[0], (getCTM()*[0,0,0])[0]); }
              }
              seen.push((getCTM()*[1,0,0,0])[0]);
            }
            seen.push((getCTM()*[1,0,0,0])[0]);
          }}
          text { !text $(seen.join(",")); }
        """)
        )
        self.assertEqual(root[-1].text, "1,2,3,1.5,3,3,2,4,3,2,0,2,2,1")
        self.assertEqual(root[0].get("cx"), "60")
        self.assertFalse(series(root, "cx"))

    def test_texture_and_text_scopes(self):
        root = self.render(
            space("""
            g transform="translate(1 0 2)" {
              plane 0 0 0 1 1 {
                g transform="translate(7 2)" {
                  text { !text $((getCTM()*[0,0])[0]); }
                }
              }
              text 0 0 1 transform="translate(0 0 1)" {
                !text $((getCTM()*[0,0,0])[2]);
                !text $((getLocalMatrix()*[0,0,0])[2]);
              }
            }
        """)
        )
        self.assertEqual([n.text for n in root.findall(".//{*}text")], ["7", "31"])

    def test_invalid_matrices_and_sample_diagnostics(self):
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
                self.render(space(f"point 0 0 0 transform={value};"))
            self.assertEqual(error.exception.code, "E_3D")
        source = animated("point 0 0 0 transform=$(t=>[1,0,0,0,0,1,0,0,0,0,1,t,0,0,0,1]);")
        for vm, engine in BACKENDS:
            with self.assertRaises(VelaError) as error:
                Compiler(source, backend=vm, backend3d=engine).compile()
            e = error.exception
            self.assertEqual((e.code, e.frame, e.details["keyframe_time"]), ("E_3D", 1, 0.5))
