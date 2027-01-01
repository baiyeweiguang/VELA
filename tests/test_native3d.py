"""The standalone renderer through VELA's public compiler API."""

import unittest

from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg

from .examples import EXAMPLES
from .test_dynamic3d import frames
from .test_space import CUBE, VIEW, ORTHO, PINHOLE, SEG, document, space


class RendererTests(unittest.TestCase):
    def test_single_renderer_and_legacy_selector(self):
        for src, scenes in ((space(SEG), 1), (document("circle! 3 4 5;"), 0)):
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
        """Instrumentation must leave output, accounting and origins unchanged."""
        outcomes = []
        for hook in (True, False):
            events = []
            vm = Compiler(
                source,
                strict_refs=True,
                seed=47,
                on_step=(lambda event, doc, events=events: events.append(event)) if hook else None,
                **options,
            )
            out = vm.compile()
            manifest = vm.manifest(out)
            counters = manifest["backend3d"]["counters"]
            outcomes.append((out, vm.steps, vm.allocated, manifest["origins"], counters))
            if hook:
                self.assertTrue(events)
        self.assertEqual(outcomes[0], outcomes[1])
        return out, counters

    def test_orbit_reference(self):
        src = (EXAMPLES / "orbit.vela").read_text(encoding="utf-8")
        program = Compiler(src).compile(target="program")
        svg, _ = program.evaluate("svg", at=0)
        self.assertNotIn(b"<animate", svg)
        animated = compile_svg(src)
        self.assertIn(b"<animate", animated)
        self.assertEqual(animated, (EXAMPLES / "orbit.svg").read_bytes())

    def test_large_limits(self):
        huge = (1 << 63) - 1
        source = space(SEG)
        vm = Compiler(source, limits=Limits(steps=huge, allocation=huge, string=huge))
        self.assertEqual(vm.compile(), compile_svg(source))
        self.assertGreater(vm.backend3d.counters["steps"], 0)
        self.assertGreater(vm.backend3d.counters["allocated"], 0)

    def test_scene_counts_preserve_single_evaluation(self):
        source = document("""
            stage! orbit=-83 {
                macro dot(x) { point3! $x 1 0 id=dot fill="url(#ink)"; }
                dot(Math.random());
            }
            defs! { linearGradient! id=ink; }
            stage! orbit=-160 { line3! 0 0 0 1 1 0; }
            stage! { emit! $({kind:"text",x:1,y:0,z:0,text:"A & B"}); }
        """)
        out, counters = self.compare(source)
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
              rect3! $(Math.random()*10-6) $(Math.random()*8-5) $(Math.random()*8-4)
                   1.75 1.25 fill=#119955 stroke=navy;
            }
            polyline3! "-6 2 -5 0 1 3 6 0 -5 0 -2 5 -3 0 -4";
            ellipse3! 0 0 0 3.125 2.675 fill=none stroke=cyan;
        """
        camera = "eye=$([0,0,7]) near=4 far=10 "
        for digits in range(7):
            with self.subTest(digits=digits):
                lens = ORTHO if digits % 2 else PINHOLE
                self.compare(space(source, camera + lens), projection_digits=digits)

    def test_mesh_modes_and_paintless_occluders(self):
        for mode in ("wireframe", "hidden", "solid"):
            for fill in ("none", "#33ccff"):
                with self.subTest(mode=mode, fill=fill):
                    source = space(
                        ""
                        + CUBE
                        + f"mesh3! $V $F mode={mode} fill={fill} stroke=black stroke-linecap=round;"
                        "point3! 0 0 0 id=center; line3! -3 0 -1 3 0 -1;",
                        "eye=$([4,3,9]) light=$([1,2,3]) " + PINHOLE,
                    )
                    out, _ = self.compare(source)
                    self.assertEqual(out.count(b'id="center"'), 1)
                    self.assertEqual(b"<circle" in out, mode == "wireframe")

    def test_analytical_curves_and_lazy_fallback(self):
        for angle, body in zip((0,0,0,0,0,32,-151), (
            "circle3! -2 0 0 1; ellipse3! 2 0 0 1 2;",
            'circle3! 0 0 0 2 fill="url(#ink)";',
            'circle3! 0 0 0 2 fill=none stroke=gold transform="rotateY(90)";',
            'ellipse3! 1 0 0 2 1 stroke=blue stroke-dasharray="1 2";',
            "circle3! 0 0 0 2; line3! -3 0 -1 3 0 -1;",
            "rect3! -1 -3 1 2 6; circle3! 0 0 0 2 fill=none stroke=red;",
            "ellipse3! 0 0 0 2 1 fill=none stroke=red;",
        ), strict=True):
            with self.subTest(body=body):
                src = space(body, VIEW + f"orbit={angle}").replace("stage!", "defs! {linearGradient! id=ink;} stage!")
                self.compare(src)

    def test_t_junction_reversed_winding_and_hole(self):
        src = space("""
            const V=[[-3,-3,0],[-1,-3,0],[-1,3,0],[-3,3,0],
                     [1,-3,0],[3,-3,0],[3,3,0],[1,3,0],
                     [-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]];
            mesh3! $V $([[0,1,2,3],[7,6,5,4],[1,4,9,8],[11,10,7,2]]) fill=teal;
            line3! -5 0 -1 5 0 -1;
        """)
        out, _ = self.compare(src)
        self.assertEqual(ET.fromstring(out)[0].get("d").count("Z"), 2)

    def test_orbit_changing_visibility(self):
        source = space("rect3! -2 -1 1 4 2; point3! 0 0 0;", VIEW+"orbit=$(180*time)")
        front, back = frames(source, 0, 1)
        self.assertEqual([len(root.findall("{*}circle")) for root in (front, back)], [0, 1])


class SceneFailureTests(unittest.TestCase):
    def test_invalid_indices_and_aliases(self):
        for body in (
            "mesh3! $([[0,0,0]]) $([[0,1,2]]);",
            "mesh3! $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,-1,1]]);",
            "mesh3! $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,1,1e25]]);",
            "mesh3! $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,1]]);",
            "polyline3! $([[0,0],[0,0,1]]);",
            "polyline3! $([[0,0,0],[0,NaN,1]]);",
        ):
            with self.subTest(body=body), self.assertRaises(VelaError):
                compile_svg(space(body))
        with self.assertRaises(VelaError):
            compile_svg(space("point3! 0 0 0;", VIEW + "orbit=$(NaN)"))
        for digits in (-1, 7, 2.5, True):
            with self.assertRaises(ValueError):
                Compiler(space(SEG), projection_digits=digits)
        src = space("const v=[[0,0,0],[0,1,0],[1,0,0]]; for(let i=0;i<20000;i++){mesh3! $v $([[0,1,2]]);}")
        with self.assertRaises(VelaError) as err:
            compile_svg(src, limits=Limits(allocation=4096))
        self.assertEqual(err.exception.details["budget"]["metric"], "allocation")

    def test_limits_restore_counts_and_shape_origin(self):
        src = document("""
            circle! 0 0 1 id=existing;
            stage! {
                macro panel(){ rect3! -2 -1 0 4 2 id=wall fill="url(#pending)"; }
                panel();
                line3! -4 0 -1 4 0 -1;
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
                vm = Compiler(src, limits=limit)
                with self.assertRaises(VelaError) as error:
                    vm.compile()
                e = error.exception
                self.assertEqual(e.code, "E_BUDGET")
                if e.offset == src.index("rect"):
                    self.assertEqual(e.origin, ("rect", e.offset))
                    self.assertEqual(e.stack[0][0], "panel")

    def test_camera_numerical_error_is_not_attributed_to_shape(self):
        # +/-100 at a 1e-15 clipping threshold yields a zero depth after interpolation.
        src = space("line3! 0 0 110 1 0 -90;", "near=1e-15 " + ORTHO)
        with self.assertRaises(VelaError) as err:
            compile_svg(src)
        self.assertEqual(err.exception.code, "E_3D")
        self.assertEqual(err.exception.offset, src.index("near="))

    def test_cancel_within_one_static_frame_and_callback_exceptions(self):
        src = document("""
            circle! 0 0 1 id=existing;
            stage! {
                line3! 0 0 2 1 0 2 id=cancelled stroke="url(#pending)";
                for(let i=0;i<500;i++){ rect3! -1 -1 $(-i/1000) 2 2; }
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
