"""Motion source language, SVG checks, runtime diagnostics and backend parity."""

import contextlib
import io
import json
import math
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, format_source
from vela.__main__ import main
from vela.preview import SourceMap

BACKENDS = ("rust",)


def document(body):
    return 'vela! 0.9;svg! "0 0 200 100" {' + body + "}"


def xml(body, **options):
    return ET.fromstring(compile_svg(document(body), **options))


class MotionTests(unittest.TestCase):
    def test_removed_authoring_forms_are_diagnostics(self):
        for body in ("!timeline dur=2s {}", "!timeline $ts {}", "circle! 0 0 2 {animate cx values=1;}",
                     "animateTransform transform rotate;", "animateMotion;", "set fill to=red;",
                     "g! transform=$(t=>rotate(t));", "!sound $([0,1]) $(s=>s);",
                     "!space3d { !orbit 90 dur=1s; point 1 2 3; }"):
            with self.subTest(body=body), self.assertRaises(VelaError):
                xml(body)

    def test_source_clock_is_not_a_clip(self):
        src = "vela! 0.9;duration! 100ms;svg! {circle! $(10*time) 1 2;}"
        scene = Compiler(src).compile(target="program")
        self.assertIn(b'cx="30"', scene.evaluate("svg", at=3)[0])
        self.assertIn(b'cx="0"', scene.evaluate("svg", at=0)[0])

    def test_range_check_and_no_fallback_snapshot(self):
        for decl in ("duration! 0s;", "duration! -1;", "duration! 1;duration! 1;"):
            with self.subTest(decl=decl), self.assertRaises(VelaError):
                compile_svg("vela! 0.9;"+decl+"svg!;")
        src = document("circle! $(Math.sin(time)) 2 3;")
        Compiler(src).check()
        with self.assertRaisesRegex(VelaError, "--start"):
            compile_svg(src)


class ProjectionQueryTests(unittest.TestCase):
    def test_camera_state_scale_and_clip(self):
        s = """
          const view={eye:[0,0,10],near:1,far:20,fx:100,fy:120,cx:100,cy:50};
          const p=d.project(view,[2,1,0]);
          d.scene! camera=$view { d.point! $({x:2,y:1,z:0}); }
          g! data-proj=$(JSON.stringify(p))
            data-again=$(JSON.stringify(d.project(view,[2,1,0])))
            data-clip=$(d.project(view,[0,0,9.9])===null?"yes":"no")
            data-out=$(JSON.stringify(d.project(view,[20,0,0])));
          const ortho={...view,mode:"ortho",fx:10,fy:12};
          d.scene! camera=$ortho {}
          g! data-p=$(JSON.stringify(d.project(ortho,[2,1,-5])));
        """
        for backend in BACKENDS:
            root = ET.fromstring(compile_svg(document(s).replace("svg! ", 'import * as d from "std:3d";svg! '), backend=backend))
            p = json.loads(root[1].get("data-proj"))
            self.assertEqual(p, [120, 38, 10, 10, 12, True])
            self.assertEqual(p[:2], [float(root[0].get("cx")), float(root[0].get("cy"))])
            self.assertEqual(root[1].get("data-clip"), "yes")
            self.assertEqual(root[1].get("data-again"), root[1].get("data-proj"))
            self.assertFalse(json.loads(root[1].get("data-out"))[-1])
            self.assertEqual(json.loads(root[2].get("data-p")), [120, 38, 10, 15, 12, True])

    def test_query_restrictions(self):
        for expr in (
            "project({},[0,1])",
            "project({},[0,0,NaN])",
            "project({orbit:Infinity},[1,2,3])",
        ):
            with self.subTest(expr=expr), self.assertRaises(VelaError):
                compile_svg('vela! 0.9;import {project} from "std:3d";svg! {const p=' + expr + ";}")
        self.assertEqual(
            xml("const camera={project:x=>x};circle! 2 3 $(camera.project(4));")[0].get("r"), "4"
        )
        with self.assertRaises(VelaError):
            compile_svg("vela! 0.9;const p=camera.project([0,1,0]);svg!;")


class SvgCheckTests(unittest.TestCase):
    def test_path_geometry(self):
        good = document('path! "M0 0 1 1"; polyline! "0 0 1 1";')
        self.assertEqual(compile_svg(good), compile_svg(good, strict_svg=True))

    def test_early_failure_and_context(self):
        src = document("""
          macro draw(k) {
            path! "M0 0L3 NaN";
          }
          circle! 0 0 3;
          for(let i=0;i<3;i++){draw(i+2);}
        """)
        self.assertIn(b"NaN", compile_svg(src))
        for backend in BACKENDS:
            events = []
            with self.assertRaises(VelaError) as err:
                Compiler(
                    src,
                    backend=backend,
                    strict_svg=True,
                    on_step=lambda e, _, events=events: events.append(e),
                ).compile()
            d = err.exception.diagnostic(src)
            self.assertEqual(d["code"], "E_SVG_PATH")
            self.assertEqual(
                (d["subpath"], d["segment"], d["coordinate"], d["value_offset"]), (1, 2, "y", 7)
            )
            self.assertEqual(d["node"]["name"], "path")
            self.assertEqual(d["calls"][-1]["name"], "draw")
            self.assertEqual(d["bindings"], {"k": 2, "i": 0})
            self.assertEqual(
                [e["kind"] for e in events if e["kind"] != "computed"], ["syntax", "node"]
            )

    def test_malformed_geometry(self):
        for code in (
            'path! "M0 0L1";',
            'path! "L0 0";',
            'path! "M0 0,A1 1 0 0 1 5 6";',
            'path! "M0 0A1 2 0 2 0 1 2";',
            'path! "M0 0Z 3 4";',
            'path! "M0 0Q1e1000 2 3 4";',
            'polygon! "0 0 1";',
            "circle! 0 1 -3;",
            'g! transform="matrix(1,2)";',
            "circle! Infinity 0 1;",
            'svg! "0 0 -10 10";',
            "rect! 0 1 NaN 4;",
        ):
            with self.subTest(code=code), self.assertRaises(VelaError):
                xml(code, strict_svg=True)

    def test_3d_strict_does_not_consume_nodes(self):
        src = ('vela! 0.9; import * as d from "std:3d"; svg! "0 0 200 100" {'
               'd.scene! camera=$({orbit:60}) { d.point! $({x:1,y:0,z:2}); '
               'd.line! $({x1:3,y1:2,z1:1,x2:4,y2:3,z2:1}); }}')
        for level in (0, 1, 2):
            out = compile_svg(src, optimization=level, strict_svg=True)
            self.assertNotIn(b"animate", out)
            self.assertEqual(out, compile_svg(src, optimization=level))

    def test_source_matching(self):
        src = document("""
          macro emit() {g! {use! #a id=bound;}}
          defs! {path! "M0 0" id=a;}
          emit();
        """)
        vm = Compiler(src, strict_refs=True, strict_svg=True)
        vm.compile()
        m = SourceMap(vm)
        row = m.trace(m.by_id["bound"])
        self.assertEqual(row["calls"][0]["name"], "emit")
        self.assertEqual(row["references"][0]["id"], "a")
        self.assertEqual(row["column"], src.splitlines()[1].index("use") + 1)


class DiagnosticTests(unittest.TestCase):
    def test_exact_limits(self):
        cases = (
            ("steps", "rect! 1 2 3 4;", 4, 5),
            ("string", 'g! title="👓👓";', 3, 4),
            ("string", 'const s=["👓","👓"].join("!");', 4, 5),
            ("array", "const a=[2,3];", 1, 2),
            ("allocation", "", 2, 64),
            ("depth", "function f(){return f();}f();", 2, 3),
            ("nodes", "circle!;", 1, 2),
            ("output", "", 1, 6),
        )
        for backend in BACKENDS:
            for metric, body, limit, used in cases:
                with self.subTest(backend=backend, metric=metric):
                    with self.assertRaises(VelaError) as err:
                        compile_svg(
                            # Keep the baseline source length (four allocation units per byte).
                            "vela! 0.9;svg!{" + body + "}",
                            backend=backend,
                            limits=Limits(**{metric: limit}),
                        )
                    self.assertEqual(err.exception.code, "E_BUDGET")
                    self.assertEqual(
                        err.exception.details["budget"],
                        {
                            "metric": metric,
                            "limit": limit,
                            "used": used,
                            "option": "--max-" + metric,
                        },
                    )

    def test_cli_diagnostics_and_preserving_output(self):
        with TemporaryDirectory() as path:
            src = Path(path) / "test.vela"
            out = Path(path) / "old.svg"
            src.write_text(document("const v=0/0;circle! $v 0 1;"), encoding="utf-8")
            out.write_bytes(b"previous")
            args = ["export", str(src), "-o", str(out), "--strict-svg"]
            for extra in ([], ["--json-errors"]):
                buf = io.StringIO()
                with contextlib.redirect_stderr(buf):
                    self.assertEqual(main(args + extra), 1)
                if extra:
                    self.assertEqual(json.loads(buf.getvalue())["bindings"]["v"], "NaN")
                else:
                    self.assertIn("v=NaN", buf.getvalue())
                self.assertEqual(out.read_bytes(), b"previous")
