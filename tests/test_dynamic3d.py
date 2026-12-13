"""Absolute motion, visibility, projected SVG surfaces and backend parity."""

import importlib.util
import unittest
from itertools import pairwise
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, format_source

from .test_space import CUBE, ORTHO, document, sampled_values, space


def animated(body, timing="dur=2s samples=2 fill=freeze", lens=ORTHO):
    return document("!timeline " + timing + " { !space3d {" + lens + body + "}}")


def tracks(root, name):
    return [n for n in root.findall(".//{*}animate") if n.get("attributeName") == name]


def series(root, name):
    return [n.get("values").split(";") for n in tracks(root, name)]


BACKENDS = [("python", "python")]
if importlib.util.find_spec("_vela_native3d"):
    BACKENDS.append(("python", "cpp"))
    if importlib.util.find_spec("_vela_nativevm"):
        BACKENDS.append(("cpp", "cpp"))

MOVE = 'point 0 0 0 transform=$(t=>"translate("+2*t+" 0 0)");'


class Dynamic(unittest.TestCase):
    def check_scene(self, src, **options):
        reference = None
        for vm_kind, renderer in BACKENDS:
            vm = Compiler(
                src,
                backend=vm_kind,
                backend3d=renderer,
                strict_svg=True,
                strict_refs=True,
                **options,
            )
            out = vm.compile()
            self.assertEqual(vm.warnings, [])
            if not vm.optimization:
                self.assertEqual(vm.byte_count, len(out))
            result = out, vm.node_count, vm.steps, vm.allocated
            if reference is None:
                reference = result
            else:
                self.assertEqual(result, reference)
        return ET.fromstring(reference[0])

    def test_clock_and_override(self):
        timing = (
            "begin=1s dur=2s end=10s repeatDur=6s samples=2 repeatCount=3 restart=never fill=freeze"
        )
        root = self.check_scene(animated(MOVE, timing))
        a = tracks(root, "cx")[0]
        for name in ("begin", "dur", "end", "repeatDur", "restart", "repeatCount", "fill"):
            self.assertIn(name + "=" + a.get(name), timing)
        root = self.check_scene(animated("!orbit 0 dur=3s samples=4 repeatCount=2;" + MOVE, timing))
        a = tracks(root, "cx")[0]
        self.assertEqual(
            (a.get("values"), a.get("dur"), a.get("repeatCount"), a.get("begin")),
            ("50;55;60;65;70", "3s", "2", "1s"),
        )
        self.assertEqual(
            series(self.check_scene(animated(MOVE, "samples=1 dur=1s")), "cx"), [["50", "70"]]
        )
        self.assertEqual(len(self.check_scene(animated("point 0 0 0;"))[0]), 0)

    def test_full_orbit_with_nonperiodic_object(self):
        for src in (space("!orbit 360 samples=2;" + MOVE), animated("!orbit 360;" + MOVE)):
            self.assertEqual(series(self.check_scene(src), "cx"), [["50", "40", "70"]])

    def test_group_callback_once_and_no_incremental_drift(self):
        src = document("""
          let calls=0;
          function path(t,i){calls++;return "translate("+i+" 0 0)";}
          !timeline samples=2 dur=3s { !space3d {
            !intrinsic ortho 10 10;
            g transform=$path {
              point 1 0 0 transform="scale(2)";
              g transform=$(t=>"rotateZ("+180*t+")") { point 0 1 0; }
            }
          }}
          text { !text $calls; }
        """)
        root = self.check_scene(src)
        self.assertEqual(root[-1].text, "3")
        self.assertEqual(series(root, "cx"), [["70", "80", "90"], ["50", "50", "70"]])
        self.assertEqual(series(root, "cy"), [["40", "50", "60"]])
        self.assertEqual(compile_svg(src), compile_svg(format_source(src, True)))

    def test_live_camera_and_first_sample_inheritance(self):
        src = document("""
        const seen=[];
        function move(t){seen.push(camera.project([1,0,0])[0]);return "scale(1)";}
        !timeline samples=2 dur=1s { !space3d {
          !camera eye=$(t=>[t,0,10]) target=$(t=>[t,0,0]) up=$(t=>[0,1,0]);
          !intrinsic fx=$(t=>100+100*t) fy=100;
          point 1 0 0 transform=$move;
        } }
        !space3d { point 1 0 0; }
        text { !text $(seen.join(",")); }
        """)
        root = self.check_scene(src)
        self.assertEqual(series(root, "cx"), [["60", "57.5", "50"]])
        self.assertEqual(root[-1].text, "60,57.5,50")
        self.assertEqual(root[1].get("cx"), "60")
        self.assertFalse(len(root[1]))

    def test_vector_forms_and_mutable_return_snapshots(self):
        src = animated("""
          const v=[0,0,10,0,0,0];
          function eye(t,i){v[0]=i;v[3]=i;return v;}
          !camera $eye;
          !light $(t=>[0,0,1]) ambient=$(t=>t);
          point 0 0 0;
        """)
        self.assertEqual(series(self.check_scene(src), "cx"), [["50", "40", "30"]])

    def test_moving_light_normals_and_reflection(self):
        root = self.check_scene(
            animated("""
          !light direction=$(t=>[0,0,1]) ambient=$(t=>t/2);
          rect -1 -1 0 2 2 fill=#f00 transform=$(t=>"rotateY("+180*t+") scale(1 2 1)");
          rect -4 -1 0 1 2 fill=#00f transform=$(t=>"scale(-1 1 1)");
        """)
        )
        self.assertEqual(
            series(root, "fill"),
            [["#ff0000", "#400000", "#800000"], ["#000000", "#000040", "#000080"]],
        )
        self.assertEqual(len(root), 2)

    def check_visibility_switch(self, track, expected):
        self.assertEqual(track.get("calcMode"), "discrete")
        frames = track.get("values").split(";")
        times = list(map(float, track.get("keyTimes").split(";")))
        changes = [times[i] for i, (a, b) in enumerate(pairwise(frames), 1) if a != b]
        self.assertEqual(len(changes), 1)
        self.assertAlmostEqual(changes[0], expected, delta=1 / 2048)
        return sampled_values(self, track, 2)

    def test_mesh_crossing_and_independent_clipping(self):
        src = animated(
            CUBE
            + """
        mesh $V $F fill=#e11 transform=$(t=>"translate(0 0 "+(3*t)+")");
        mesh $V $F fill=#11e transform=$(t=>"translate(0 0 "+(1-2*t)+")");
        line -4 0 -3 4 0 -3 stroke=black;
        """
        )
        # The front faces exchange depth at 3t = 1 - 2t.
        for level in range(3):
            root = self.check_scene(src, optimization=level)
            red, blue = [self.check_visibility_switch(a, 0.2) for a in tracks(root, "d")]
            self.assertEqual(red[0], "M0 0")
            self.assertNotEqual(red[0], blue[0])
            self.assertEqual(blue[1:], [red[0], red[0]])
            self.assertEqual(red[1:], blue[:1] * 2)
            self.assertEqual(root[-1].get("d").upper().count("M"), 2)

    def test_moving_hidden_mesh_cuts_lines_but_wireframe_does_not(self):
        body = """
          line -2 0 0 2 0 0 stroke=blue;
          mesh $([[-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]]) $([[0,1,2,3]])
            mode=hidden transform=$(t=>"translate(0 0 "+(3*t-1)+")");
        """
        hidden = self.check_scene(animated(body))
        line = self.check_visibility_switch(tracks(hidden, "d")[0], 1 / 3)
        self.assertEqual(line, ["M30 50L70 50"] + ["M30 50L40 50M60 50L70 50"] * 2)
        wire = self.check_scene(animated(body.replace("hidden", "wireframe")))
        self.assertEqual(wire[0].get("d"), "M30 50L70 50")
        self.assertFalse(series(wire, "d"))

    def test_moving_clip_boundary_includes_exact_plane(self):
        root = self.check_scene(animated("!camera near=$(t=>9+2*t);point 0 0 0;"))
        self.assertEqual(series(root, "display"), [["inline", "inline", "none"]])

    def test_seed_and_macro_execute_once_per_declaration(self):
        src = animated("""
          !seed 71;
          macro pair(){
            g transform=$(t=>"translate("+Math.random()+" 0 0)") {
              point $(Math.random()) 0 0;
              point 0 1 0;
            }
          }
          pair();
        """)
        self.check_scene(src)
        for b, backend3d in BACKENDS:
            vm = Compiler(src, backend=b, backend3d=backend3d)
            vm.compile()
            self.assertEqual(vm.random_calls, 4)

    def test_clipped_ellipse_and_wireframe(self):
        root = self.check_scene(
            animated("""
          ellipse 0 0 0 1 .5 fill=none stroke=green transform=$(t=>"translate("+t+" 0 0) rotateX("+45*t+")");
          line -4 1 0 4 1 0 transform=$(t=>"translate(0 "+t+" 0)");
        """)
        )
        self.assertIn("A", series(root, "d")[0][0])
        self.assertEqual(len(series(root, "d")[1]), 3)
        self.check_scene(
            animated("""
          circle 0 0 0 1 transform=$(t=>"translate("+(4*t)+" 0 0)");
          rect -1 -1 1 2 2 fill=red;
        """)
        )

    def test_bad_samples_have_time_and_no_partial_commit(self):
        for field, body in [
            ("transform", 'point 0 0 0 transform=$(t=>"scale("+(1-2*t)+")");'),
            ("!camera", "!camera eye=$(t=>[0,0,10-20*t]);"),
            ("!intrinsic", "!intrinsic fx=$(t=>1-2*t);"),
            ("!light", "!light $(t=>[0,0,1-2*t]);"),
        ]:
            for vm_kind, renderer in BACKENDS:
                events = []
                vm = Compiler(
                    animated(body, lens=""),
                    backend=vm_kind,
                    backend3d=renderer,
                    on_step=lambda ev, doc, events=events: events.append(ev),
                )
                with self.subTest(field=field), self.assertRaises(VelaError) as err:
                    vm.compile()
                e = err.exception
                self.assertEqual(
                    (e.frame, e.details["keyframe_time"], e.details["attribute"]), (1, 0.5, field)
                )
                self.assertFalse(any(ev["kind"] == "node" for ev in events))

    def test_invalid_configuration(self):
        for src in [
            space(MOVE),
            animated("!camera $(t=>[0,0]);"),
            animated("!camera eye=$(t=>[0,0,10]) ex=5;"),
            animated("!light 1 0 0 ambient=$(t=>t+1);"),
            animated("!camera ey=$(t=>t); !orbit 360 samples=3;"),
            animated(MOVE, "dur=indefinite"),
            animated("!orbit $(t=>360*t);"),
        ]:
            with self.subTest(src=src), self.assertRaises(VelaError):
                compile_svg(src)

    def test_array_budget(self):
        with self.assertRaises(VelaError) as err:
            compile_svg(animated(MOVE, "dur=1s samples=10"), limits=Limits(array=10))
        self.assertEqual(err.exception.code, "E_BUDGET")

    def test_plane_facing_camera_and_ortho(self):
        for lens in (ORTHO, "!intrinsic 100 100;"):
            root = self.check_scene(
                space(
                    """
              plane -2 -1 0 4 2 viewBox="10 20 80 40" {
                text 0 0 { !text "A & B"; }
              }""",
                    view=lens,
                )
            )
            self.assertEqual(root[-1][0].get("transform"), "matrix(0.5 0 0 0.5 25 30)")
            self.assertEqual(root[0][0][0].text, "A & B")
            self.assertEqual(root[0][1][0].get("href"), "#" + root[1].get("id"))

    def test_panel_perspective_shares_source(self):
        src = animated(
            """
           plane -2 -1 0 4 2 viewBox="0 0 40 20" transform=$(t=>"rotateY("+t*55+")") {
             rect 0 0 40 20 id=base fill=gold {animate opacity values=$(t=>t);}
           }
           rect -1 -1 1 1 2 fill=red;
        """,
            lens="!intrinsic 100 100;",
        )
        root = self.check_scene(src)
        self.assertEqual(len(root.findall(".//*[@id='base']")), 1)
        self.assertEqual(series(root, "opacity"), [["0", "0.5", "1"]])
        self.assertGreater(len(root.findall(".//{*}use")), 5)
        self.assertEqual(len(tracks(root, "display")), 3)
        self.assertFalse(root.findall(".//{*}image"))
        self.assertFalse(root.findall(".//{*}script"))
        self.check_scene(src, optimization=2)

    def test_near_plane_clip_and_resolution(self):
        body = '!camera 0 0 3 near=2;!intrinsic 48 48;plane -2 -1 0 4 2 transform="rotateY(60)" tolerance=T {circle 1 1 1;}'

        def count(t):
            return len(self.check_scene(space(body.replace("T", t), view="")).findall(".//{*}use"))

        self.assertGreater(count(".15"), count("1.5"))

    def test_invalid_planes_and_id_collisions(self):
        for suffix in [
            ";",
            "fill=none {}",
            "tolerance=0 {}",
            'viewBox="0 0 -1 1" {}',
            'viewBox="1e24 0 1 1" {}',
            "opacity=.5 {}",
            "{ !space3d {} }",
            "{g id=__vela_plane_0_content;}",
        ]:
            with self.subTest(suffix=suffix), self.assertRaises(VelaError):
                compile_svg(space("plane 0 0 0 2 2 " + suffix))
