"""The standalone renderer through VELA's public compiler API."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg

from .examples import EXAMPLES
from .test_space import CUBE, ORTHO, PINHOLE, SEG, document, space


class RendererTests(unittest.TestCase):
    def test_single_renderer_and_legacy_selector(self):
        for src, scenes in ((space(SEG), 1), (document("circle 3 4 5;"), 0)):
            vm = Compiler(src)
            output = vm.compile()
            info = vm.manifest(output)["backend3d"]
            self.assertEqual(info["used"], "rust")
            self.assertEqual(info["counters"]["scenes"], scenes)
            for name in ("auto", "rust"):
                self.assertEqual(compile_svg(src, backend3d=name), output)
            with self.assertWarns(DeprecationWarning):
                self.assertEqual(compile_svg(src, backend3d="python"), output)
        with self.assertRaises(ValueError):
            Compiler(space(SEG), backend3d="unknown")

    def compare(self, source, **options):
        """Step hooks serialize sampling. Check both instrumented and parallel runs."""
        outcomes = []
        for jobs, hook in ((1, True), (4, True), (4, False)):
            events = []
            vm = Compiler(
                source,
                jobs=jobs,
                strict_refs=True,
                seed=47,
                on_step=(lambda event, doc, events=events: events.append(event)) if hook else None,
                **options,
            )
            out = vm.compile()
            manifest = vm.manifest(out)
            counters = manifest["backend3d"]["counters"]
            outcomes.append((out, vm.steps, vm.allocated, manifest["origins"], counters))
            if jobs == 1:
                reference_events = events
            elif hook:
                self.assertEqual(events, reference_events)
        self.assertEqual(outcomes[0], outcomes[1])
        self.assertEqual(outcomes[0], outcomes[2])
        return out, counters

    def test_orbit_reference_and_accounting(self):
        out, counters = self.compare((EXAMPLES / "orbit.vela").read_text(encoding="utf-8"))
        self.assertEqual(out, (EXAMPLES / "orbit.svg").read_bytes())
        self.assertEqual(counters["frames"], 120)
        self.assertGreater(counters["refinement_frames"], 0)

    def test_large_limits(self):
        huge = (1 << 63) - 1
        source = space(SEG)
        vm = Compiler(source, limits=Limits(steps=huge, allocation=huge, string=huge))
        self.assertEqual(vm.compile(), compile_svg(source))
        self.assertGreater(vm.backend3d.counters["steps"], 0)
        self.assertGreater(vm.backend3d.counters["allocated"], 0)

    def test_scene_and_frame_counts_preserve_single_evaluation(self):
        source = document("""
            !space3d {
                !orbit -360 samples=8;
                macro dot(x) { point $x 1 0 id=dot fill="url(#ink)"; }
                dot(Math.random());
            }
            defs { linearGradient id=ink; }
            !space3d { !orbit -160 samples=5; line 0 0 0 1 1 0; }
            !space3d { text 1 0 0 { !text "A & B"; } }
        """)
        out, counters = self.compare(source)
        self.assertEqual(counters["frames"], 8 + 6 + 1)
        self.assertEqual(counters["scenes"], 3)
        self.assertEqual(out.count(b'id="dot"'), 1)
        self.assertIn(b"A &amp; B", out)
        vm = Compiler(source, backend3d="auto", seed=47)
        self.assertEqual(vm.compile(), out)
        self.assertEqual(vm.random_calls, 1)
        self.assertEqual(vm.manifest(out)["backend3d"]["used"], "rust")

    def test_random_occlusion_and_precision(self):
        # Include more faces than fit in a BVH leaf, both depth signs and frustum cuts.
        source = """
            for(let i=0;i<17;i++){
              rect $(Math.random()*10-6) $(Math.random()*8-5) $(Math.random()*8-4)
                   1.75 1.25 fill=#119955 stroke=navy;
            }
            polyline "-6 2 -5 0 1 3 6 0 -5 0 -2 5 -3 0 -4";
            ellipse 0 0 0 3.125 2.675 fill=none stroke=cyan;
        """
        camera = "!camera 0 0 7 near=4 far=10;"
        for digits in range(7):
            with self.subTest(digits=digits):
                lens = ORTHO if digits % 2 else PINHOLE
                self.compare(space(source, camera + lens), projection_digits=digits)

    def test_mesh_modes_and_paintless_occluders(self):
        for mode in ("wireframe", "hidden", "solid"):
            for fill in ("none", "#33ccff"):
                with self.subTest(mode=mode, fill=fill):
                    source = space(
                        "!light 1 2 3;"
                        + CUBE
                        + f"mesh $V $F mode={mode} fill={fill} stroke=black stroke-linecap=round;"
                        "point 0 0 0 id=center; line -3 0 -1 3 0 -1;",
                        "!camera 4 3 9;" + PINHOLE,
                    )
                    out, _ = self.compare(source)
                    self.assertEqual(out.count(b'id="center"'), 1)
                    self.assertEqual(b"<circle" in out, mode == "wireframe")

    def test_analytical_curves_and_lazy_fallback(self):
        for body in (
            "circle -2 0 0 1; ellipse 2 0 0 1 2;",
            'circle 0 0 0 2 fill="url(#ink)";',
            'circle 0 0 0 2 fill=none stroke=gold transform="rotateY(90)";',
            'ellipse 1 0 0 2 1 stroke=blue stroke-dasharray="1 2";',
            "circle 0 0 0 2; line -3 0 -1 3 0 -1;",
            "!orbit 360 samples=8; rect -1 -3 1 2 6; circle 0 0 0 2 fill=none stroke=red;",
            "!orbit -180 samples=9; ellipse 0 0 0 2 1 fill=none stroke=red;",
        ):
            with self.subTest(body=body):
                src = space(body).replace("!space3d", "defs {linearGradient id=ink;} !space3d")
                self.compare(src)

    def test_t_junction_reversed_winding_and_hole(self):
        src = space("""
            const V=[[-3,-3,0],[-1,-3,0],[-1,3,0],[-3,3,0],
                     [1,-3,0],[3,-3,0],[3,3,0],[1,3,0],
                     [-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]];
            mesh $V $([[0,1,2,3],[7,6,5,4],[1,4,9,8],[11,10,7,2]]) fill=teal;
            line -5 0 -1 5 0 -1;
        """)
        out, _ = self.compare(src)
        self.assertEqual(ET.fromstring(out)[0].get("d").count("Z"), 2)

    def test_orbit_changing_visibility(self):
        out, _ = self.compare(
            space("""
            !orbit -360 samples=8;
            rect -2 -1 1 4 2; point 0 0 0; text 0 0 0 { !text "anchor"; }
        """)
        )
        self.assertIn(b'attributeName="display"', out)
        self.assertIn(b"M0 0", out)
        self.assertIn(b'calcMode="discrete"', out)


class SceneFailureTests(unittest.TestCase):
    def test_invalid_indices_aliases_and_clock_options(self):
        for body in (
            "mesh $([[0,0,0]]) $([[0,1,2]]);",
            "mesh $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,-1,1]]);",
            "mesh $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,1,1e25]]);",
            "mesh $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,1]]);",
            "polyline $([[0,0],[0,0,1]]);",
            "polyline $([[0,0,0],[0,NaN,1]]);",
            "!orbit 360 samples=2049; point 0 0 0;",
            "!orbit $(NaN); point 0 0 0;",
        ):
            with self.subTest(body=body), self.assertRaises(VelaError):
                compile_svg(space(body))
        for digits in (-1, 7, 2.5, True):
            with self.assertRaises(ValueError):
                Compiler(space(SEG), projection_digits=digits)
        src = space("const v=[[0,0,0],[0,1,0],[1,0,0]]; for(let i=0;i<20000;i++){mesh $v $([[0,1,2]]);}")
        with self.assertRaises(VelaError) as err:
            compile_svg(src, limits=Limits(allocation=4096))
        self.assertEqual(err.exception.details["budget"]["metric"], "allocation")

    def test_limits_restore_counts_and_shape_origin(self):
        src = document("""
            circle 0 0 1 id=existing;
            !space3d {
                macro panel(){ rect -2 -1 0 4 2 id=wall fill="url(#pending)"; }
                panel();
                line -4 0 -1 4 0 -1;
            }
        """)
        base = Compiler(src)
        base.compile()
        for limit in (
            Limits(steps=base.steps // 2),
            Limits(allocation=base.allocated // 2),
            Limits(string=25),
            Limits(nodes=3),
            Limits(output=150),
        ):
            with self.subTest(limit=limit):
                outcomes = []
                for jobs in (1, 4):
                    vm = Compiler(src, jobs=jobs, limits=limit)
                    with self.assertRaises(VelaError) as error:
                        vm.compile()
                    e = error.exception
                    self.assertEqual(e.code, "E_BUDGET")
                    outcomes.append((vm.steps, vm.allocated, e.offset, e.details))
                self.assertEqual(*outcomes)
                if e.offset == src.index("rect"):
                    self.assertEqual(e.origin, ("rect", e.offset))
                    self.assertEqual(e.stack[0][0], "panel")

    def test_camera_numerical_error_is_not_attributed_to_shape(self):
        # +/-100 at a 1e-15 clipping threshold yields a zero depth after interpolation.
        src = space("line 0 0 110 1 0 -90;", "!camera near=1e-15;" + ORTHO)
        for jobs in (1, 4):
            with self.assertRaises(VelaError) as err:
                compile_svg(src, jobs=jobs)
            self.assertEqual(err.exception.code, "E_3D")
            self.assertEqual(err.exception.offset, src.index("!camera"))

    def test_cancel_within_one_static_frame_and_callback_exceptions(self):
        src = document("""
            circle 0 0 1 id=existing;
            !space3d {
                line 0 0 2 1 0 2 id=cancelled stroke="url(#pending)";
                for(let i=0;i<500;i++){ rect -1 -1 $(-i/1000) 2 2; }
            }
        """)
        for failure in (None, LookupError("interrupt"), KeyboardInterrupt()):
            events = []
            polls = 0

            def cancel():
                nonlocal polls
                if any(e["kind"] == "node" for e in events):
                    polls += 1
                    if polls == 50:
                        if failure:
                            raise failure
                        return True
                return False

            vm = Compiler(src, cancel=cancel, on_step=lambda event, doc: events.append(event))
            with self.assertRaises(type(failure) if failure else VelaError) as error:
                vm.compile()
            self.assertEqual(polls, 50)
            self.assertEqual([e["name"] for e in events if e["kind"] == "node"], ["circle"])
            if failure:
                self.assertIs(error.exception, failure)
            else:
                self.assertEqual(error.exception.code, "E_BUDGET")
                self.assertGreater(vm.steps, 0)
