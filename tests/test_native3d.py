"""Exercise the optional scene backend through VELA's public compiler API."""

from __future__ import annotations

import importlib
import importlib.util
import json
import os
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg
from vela.__main__ import main

from .examples import EXAMPLES
from .test_space import CUBE, ORTHO, PINHOLE, SEG, document, space

EXTENSION = "_vela_native3d"
NATIVE = importlib.util.find_spec(EXTENSION) is not None


class BackendSelectionTests(unittest.TestCase):
    def test_no_extension_import_for_2d_or_forced_python(self):
        with (
            patch.dict(os.environ, VELA_3D_BACKEND="cpp"),
            patch.object(importlib, "import_module", side_effect=AssertionError("import")),
        ):
            vm = Compiler(document("circle 3 4 5;"))
            info = vm.manifest(vm.compile())["backend3d"]
            self.assertEqual(info["requested"], "cpp")
            self.assertIsNone(info["used"])
            self.assertNotIn("timings", info)
            vm = Compiler(space(SEG), backend3d="python")
            self.assertEqual(vm.manifest(vm.compile())["backend3d"]["used"], "python")

    def test_auto_only_falls_back_for_absent_extension(self):
        src = space(SEG)
        expected = compile_svg(src, backend3d="python")
        missing = ModuleNotFoundError("not installed", name=EXTENSION)
        with (
            patch.object(importlib, "import_module", side_effect=missing),
            patch.object(importlib.util, "find_spec", return_value=None),
        ):
            vm = Compiler(src, backend3d="auto")
            out = vm.compile()
            self.assertEqual(out, expected)
            self.assertEqual(vm.manifest(out)["backend3d"]["used"], "python")
            with self.assertRaises(VelaError) as err:
                compile_svg(src, backend3d="cpp")
            self.assertEqual(err.exception.code, "E_BACKEND")

        for problem in (
            {"side_effect": ModuleNotFoundError("missing dependency", name="dependency")},
            {"side_effect": ImportError("broken binary")},
            {"side_effect": OSError("missing shared library")},
            {"return_value": SimpleNamespace(API_VERSION=-1)},
            {"return_value": SimpleNamespace(API_VERSION=1)},
            {"return_value": SimpleNamespace(API_VERSION=2)},
            {"return_value": SimpleNamespace(API_VERSION=3)},
            {"return_value": SimpleNamespace(API_VERSION=4)},
            {"return_value": SimpleNamespace(API_VERSION=5)},
            {"return_value": SimpleNamespace(API_VERSION=6)},
            {"return_value": SimpleNamespace(API_VERSION=7)},
        ):
            with (
                self.subTest(problem=problem),
                patch.object(importlib, "import_module", **problem),
            ):
                for mode in ("auto", "cpp"):
                    with self.assertRaises(VelaError) as err:
                        compile_svg(src, backend3d=mode)
                    self.assertEqual(err.exception.code, "E_BACKEND")
                    self.assertEqual(err.exception.offset, src.index("!space3d"))

    def test_broken_install_is_not_absence(self):
        with (
            patch.object(importlib, "import_module", side_effect=ModuleNotFoundError(name=EXTENSION)),
            patch.object(importlib.util, "find_spec", return_value=object()),
        ):
            with self.assertRaises(VelaError) as err:
                compile_svg(space(SEG), backend3d="auto")
            self.assertEqual(err.exception.code, "E_BACKEND")

    def test_cli_overrides_environment(self):
        with (
            TemporaryDirectory() as folder,
            patch.dict(os.environ, VELA_3D_BACKEND="cpp"),
        ):
            src = Path(folder) / "case.vela"
            manifest = src.with_suffix(".json")
            src.write_text(space(SEG), encoding="utf-8")
            args = [
                "check",
                str(src),
                "--manifest",
                str(manifest),
                "--3d-backend",
                "python",
            ]
            self.assertEqual(main(args), 0)
            info = json.loads(manifest.read_text(encoding="utf-8"))["backend3d"]
            self.assertEqual((info["requested"], info["used"]), ("python", "python"))


@unittest.skipUnless(NATIVE, "install the optional native extension")
class NativeParityTests(unittest.TestCase):
    def compare(self, source, **options):
        """Compare actual outputs and accounting, including the step event stream."""
        runs = {}
        for backend in ("python", "cpp"):
            events = []
            vm = Compiler(
                source,
                backend3d=backend,
                strict_refs=True,
                seed=47,
                on_step=lambda event, doc, events=events: events.append(event),
                **options,
            )
            out = vm.compile()
            manifest = vm.manifest(out)
            info = manifest["backend3d"]
            self.assertEqual(info["used"], backend)
            runs[backend] = (out, vm.steps, vm.allocated, manifest["origins"], events)
        self.assertEqual(runs["python"], runs["cpp"])
        return out, info["counters"]

    def test_orbit_reference_and_accounting(self):
        out, counters = self.compare((EXAMPLES / "orbit.vela").read_text(encoding="utf-8"))
        self.assertEqual(out, (EXAMPLES / "orbit.svg").read_bytes())
        self.assertEqual(counters["frames"], 120)
        self.assertGreater(counters["refinement_frames"], 0)

    def test_large_limits_and_opt_in_timing(self):
        huge = 1 << 80
        source = space(SEG)
        vm = Compiler(source, backend3d="auto", profile3d=True,
                      limits=Limits(steps=huge, allocation=huge, string=huge))
        out = vm.compile()
        self.assertEqual(out, compile_svg(source, backend3d="python"))
        info = vm.manifest(out)["backend3d"]
        self.assertEqual(info["used"], "cpp")
        self.assertEqual(set(info["timings"]), {"collect", "pack", "kernel", "unpack", "assemble"})
        self.assertTrue(all(number >= 0 for number in info["timings"].values()))

    def test_one_native_call_per_frozen_scene(self):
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
        native = importlib.import_module(EXTENSION)
        with (
            patch.dict(os.environ, VELA_3D_BACKEND="python"),
            patch.object(native, "render_scene", wraps=native.render_scene) as render,
        ):
            out, counters = self.compare(source)
            self.assertEqual(render.call_count, 3)
        self.assertEqual(counters["frames"], 8 + 6 + 1)
        self.assertEqual(counters["scenes"], 3)
        self.assertEqual(out.count(b'id="dot"'), 1)
        self.assertIn(b"A &amp; B", out)
        vm = Compiler(source, backend3d="auto", seed=47)
        self.assertEqual(vm.compile(), out)
        self.assertEqual(vm.random_calls, 1)
        self.assertEqual(vm.manifest(out)["backend3d"]["used"], "cpp")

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


@unittest.skipUnless(NATIVE, "install the optional native extension")
class NativeFailureTests(unittest.TestCase):
    def assert_uncommitted(self, vm, events):
        self.assertEqual(vm.references.ids, {"existing"})
        self.assertFalse(vm.references.pending)
        self.assertEqual(len(vm.document.nodes[0].children), 1)
        self.assertEqual([e["name"] for e in events if e["kind"] == "node"], ["circle"])

    def test_limits_restore_counts_and_shape_origin(self):
        src = document("""
            circle 0 0 1 id=existing;
            !space3d {
                macro panel(){ rect -2 -1 0 4 2 id=wall fill="url(#pending)"; }
                panel();
                line -4 0 -1 4 0 -1;
            }
        """)
        native = importlib.import_module(EXTENSION)
        render = native.render_scene
        vm = Compiler(src, backend3d="cpp")

        def measured(*args, **kwargs):
            nonlocal start_steps, start_allocated
            start_steps, start_allocated = vm.steps, vm.allocated
            return render(*args, **kwargs)

        start_steps = start_allocated = None
        with patch.object(native, "render_scene", measured):
            vm.compile()
        for limit in (
            Limits(steps=start_steps + 1),
            Limits(allocation=start_allocated + 1),
            Limits(string=25),
            Limits(nodes=3),
            Limits(output=150),
        ):
            with self.subTest(limit=limit):
                outcomes = []
                for mode in ("python", "cpp"):
                    events = []
                    vm = Compiler(
                        src,
                        backend3d=mode,
                        limits=limit,
                        on_step=lambda event, doc, events=events: events.append(event),
                    )
                    with self.assertRaises(VelaError) as error:
                        vm.compile()
                    e = error.exception
                    self.assertEqual(e.code, "E_BUDGET")
                    self.assert_uncommitted(vm, events)
                    outcomes.append((vm.steps, vm.allocated, e.offset))
                self.assertEqual(*outcomes)
                if e.offset == src.index("rect"):
                    self.assertEqual(e.origin, ("rect", e.offset))
                    self.assertEqual(e.stack[0][0], "panel")

    def test_camera_numerical_error_is_not_attributed_to_shape(self):
        # +/-100 at a 1e-15 clipping threshold yields a zero depth after interpolation.
        src = space("line 0 0 110 1 0 -90;", "!camera near=1e-15;" + ORTHO)
        for mode in ("cpp", "python"):
            with self.assertRaises(VelaError) as err:
                compile_svg(src, backend3d=mode)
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
        native = importlib.import_module(EXTENSION)
        render = native.render_scene

        def checked(*args, **kwargs):
            nonlocal active, before
            active, before = True, vm.steps
            try:
                return render(*args, **kwargs)
            finally:
                active = False

        def cancel():
            nonlocal polls
            if active:
                polls += 1
                if polls == 3:
                    if failure:
                        raise failure
                    return True
            return False

        with patch.object(native, "render_scene", checked):
            for failure in (None, LookupError("interrupt"), KeyboardInterrupt()):
                active = False
                before = polls = 0
                events = []
                vm = Compiler(
                    src,
                    backend3d="cpp",
                    cancel=cancel,
                    on_step=lambda event, doc, events=events: events.append(event),
                )
                with self.assertRaises(type(failure) if failure else VelaError) as err:
                    vm.compile()
                self.assertEqual(polls, 3)
                if failure:
                    self.assertIs(err.exception, failure)
                else:
                    self.assertEqual(err.exception.code, "E_BUDGET")
                    self.assertGreater(vm.steps, before)
                self.assert_uncommitted(vm, events)

    def test_auto_does_not_retry_on_failed_render(self):
        native = importlib.import_module(EXTENSION)
        with patch.object(native, "render_scene", side_effect=RuntimeError("broken kernel")) as run:
            with self.assertRaisesRegex(VelaError, "broken kernel") as err:
                compile_svg(space(SEG), backend3d="auto")
            self.assertEqual(err.exception.code, "E_BACKEND")
            run.assert_called_once()
