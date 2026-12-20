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
    return '!vela 0.3;svg "0 0 200 100" {' + body + "}"


def xml(body, **options):
    return ET.fromstring(compile_svg(document(body), **options))


class TimelineTests(unittest.TestCase):
    def test_overridden_timing_and_values(self):
        body = """
          const keys=[0,.25,1];
          let n=0;
          !timeline ...({samples:n++,dur:"-1s",keyTimes:[1,0]})
              dur=2s keyTimes=$keys samples=$((keys[1]=.75)*4) {
            g {animate opacity values=$(t=>++n) values=$(t=>t);}
          }
          g data-count=$n;
        """
        for backend in BACKENDS:
            root = xml(body, backend=backend)
            self.assertEqual(root[0][0].get("dur"), "2s")
            self.assertEqual(root[0][0].get("keyTimes"), "0;0.25;1")
            self.assertEqual(root[0][0].get("values"), "0;0.25;1")
            self.assertEqual(root[1].get("data-count"), "1")

    def test_timing_override_errors(self):
        for backend in BACKENDS:
            for fields, code in (
                ("samples=$missing samples=2", "E_NAME"),
                ("samples=$(undefined) samples=2", "E_SVG_VALUE"),
                ("samples=2\nsamples=0", "E_TIMELINE"),
                ("dur=1s\ndur=-1s", "E_TIMELINE"),
                ("keyTimes=$([0,1])\nkeyTimes=$([1,0])", "E_SVG_ANIMATION"),
            ):
                source = document("!timeline " + fields + " {}")
                with self.subTest(backend=backend, fields=fields):
                    with self.assertRaises(VelaError) as err:
                        compile_svg(source, backend=backend)
                    self.assertEqual(err.exception.code, code)
                    self.assertEqual(err.exception.diagnostic(source)["line"], 1 + fields.count("\n"))

    def test_svg_sampling_uses_first_slot_and_last_callback(self):
        body = """
          let calls=0;
          !timeline samples=1 {
            g {animate opacity transform=none values=$(t=>calls)
               transform=$(t=>[1,0,0,1,++calls,0]);}
          }
        """
        for backend in BACKENDS:
            self.assertEqual(xml(body, backend=backend)[0][0].get("values"), "2;2")

    def test_array_values_vector_and_keys(self):
        root = xml("""
          polygon $([[0,0],[0,10],[12,4]]);
          polyline points=$([1,2,3,4]);
          g {
            animate opacity values=$([0,1,.5]) keyTimes=$([0,.75,1]) dur=2s;
            animateTransform transform rotate values=$([[0,1,2],[360,1,2]]) dur=2s;
            animate fill values=$(["red","#fed"]) dur=2s;
            animate d values=$(["M0 0L2 3","M0 0L3 4"]) dur=2s;
            animateMotion path="M0 0H100" keyPoints=$([0,.7,1]) keyTimes=$([0,.5,1]) calcMode=linear dur=1s;
            animate opacity values=$([0,1]) calcMode=spline keySplines=$([[0,.1,.8,1]]) dur=1s;
          }
        """)
        self.assertEqual(root[0].get("points"), "0 0 0 10 12 4")
        self.assertEqual(root[1].get("points"), "1 2 3 4")
        self.assertEqual(
            [n.get("values") for n in root[2]][:4],
            ["0;1;0.5", "0 1 2;360 1 2", "red;#fed", "M0 0L2 3;M0 0L3 4"],
        )
        self.assertEqual(root[2][0].get("keyTimes"), "0;0.75;1")
        self.assertEqual(root[2][4].get("keyPoints"), "0;0.7;1")
        self.assertEqual(root[2][5].get("keySplines"), "0 0.1 0.8 1")

    def test_macro_nested_clocks_and_overrides(self):
        src = document("""
          macro row() { circle 1 2 3 {animate cx values=$(t=>10*t);} }
          !timeline samples=2 dur=4s repeatCount=indefinite begin="-1s" {
            row();
            !timeline dur=1s samples=1 { row(); }
            g {animate opacity dur=3s values=$([0,1]);}
            row();
          }
          g {animate fill values="red;blue";}
        """)
        for backend in BACKENDS:
            vm = Compiler(src, backend=backend)
            out = vm.compile()
            self.assertEqual(vm.byte_count, len(out))
            self.assertEqual(compile_svg(format_source(src, True), backend=backend), out)
            root = ET.fromstring(out)
            self.assertEqual(len(root), 5)
            self.assertEqual([g[0].get("dur") for g in root], ["4s", "1s", "3s", "4s", None])
            self.assertEqual(
                [g[0].get("values") for g in root], ["0;5;10", "0;10", "0;1", "0;5;10", "red;blue"]
            )
            self.assertEqual(root[0][0].get("begin"), "-1s")
            self.assertIsNone(root[1][0].get("repeatCount"))
            self.assertNotIn(b"timeline", out)
            self.assertNotIn(b"samples", out)

    def test_sampling_and_immediate_copy(self):
        body = """
          const v=[0,0], times=[0,.125,1];
          let calls=0;
          !timeline dur=1s samples=64 {
            g {
              animateTransform transform translate
                values=$((t,i)=>{ calls++; v[0]=t*100; v[1]=i;return v; })
                keyTimes=$times;
              animate opacity values=$([0,1]);
            }
          }
          rect 0 0 $calls 1;
        """
        root = xml(body)
        self.assertEqual(root[0][0].get("values"), "0 0;12.5 1;100 2")
        self.assertEqual(root[0][1].get("values"), "0;1")
        self.assertEqual(root[1].get("width"), "3")
        src = document(body)
        self.assertEqual(compile_svg(src, numeric=False), compile_svg(src, numeric=True))

    def test_sampling_clocks(self):
        root = xml("""!timeline dur=1s samples=2 {
           path "M0 0" {
             animate d values=$(t=>`M0 0L${10*t} 1`);
             animate visibility values=$(t=>t<.5?"hidden":"visible") calcMode=discrete;
             animateMotion values=$((t,i)=>[i,t]);
           }
        }""")
        self.assertEqual(root[0][0].get("values"), "M0 0L0 1;M0 0L5 1;M0 0L10 1")
        self.assertEqual(root[0][1].get("keyTimes"), "0;0.5;1")
        self.assertEqual(root[0][2].get("calcMode"), "linear")
        self.assertEqual(root[0][2].get("values"), "0 0;1 0.5;2 1")

    def test_callback_diagnostics(self):
        src = document("""
          macro part(k) {
            !timeline samples=4 dur=1s {g {
              animate cx values=$((t,i)=>{if(i===2){return missing;}return t;});
            }}
          }
          part(7);
        """)
        reports = []
        for backend in BACKENDS:
            with self.assertRaises(VelaError) as err:
                compile_svg(src, backend=backend)
            d = err.exception.diagnostic(src)
            self.assertEqual(d["keyframe"], 2)
            self.assertEqual(d["keyframe_count"], 5)
            self.assertEqual(d["keyframe_time"], 0.5)
            self.assertEqual(d["node"]["name"], "animate")
            self.assertEqual(d["offset"], src.index("missing"))
            self.assertEqual(d["bindings"]["i"], 2)
            self.assertEqual(d["bindings"]["k"], 7)
            self.assertEqual([c["name"] for c in d["calls"]], ["part", "<lambda>"])
            reports.append(d)
        self.assertEqual(reports[0], reports[-1])

    def test_only_winning_fields_are_sampled(self):
        body = """
          let calls=0;
          const old=t=>{calls++; return t;};
          !timeline dur=1s samples=1 ...({samples:2,dur:"2s"}) {
            g ...({transform:old}) transform="translate(3)" {
              animate opacity values=$old values="0;1";
              animate x values=$old ...({values:t=>2*t});
            }
          }
          g data-calls=$calls;
        """
        for backend in BACKENDS:
            root = xml(body, backend=backend, strict_svg=True)
            self.assertEqual(root[0].get("transform"), "translate(3)")
            self.assertEqual([a.get("values") for a in root[0]], ["0;1", "0;1;2"])
            self.assertEqual(root[0][1].get("dur"), "2s")
            self.assertEqual(root[1].get("data-calls"), "0")

    def test_disallowed_sequences_and_clocks(self):
        for body in (
            "path $([1,2]);",
            "circle 0 0 $([3]);",
            "polygon $([[1]]);",
            "polygon $([1,2,3]);",
            "animate opacity values=$(t=>t);",
            "animate x values=$([1,NaN]);",
            'animate x values=$([0,"1;2"]);',
            "animate x values=$([]);",
            "animateTransform transform translate values=$([[1,2],[1,2,3]]);",
            "!timeline samples=0 {}",
            "!timeline samples=2049 {}",
            "!timeline dur=-2s {}",
            "!timeline src=1 {}",
            "!space3d { !timeline dur=1s {} }",
            "!timeline dur=1s {animate cx values=$(t=>0/0);}",
            "!timeline dur=1s {animate cx values=$(t=>t) calcMode=paced;}",
            "!timeline dur=1s {animate cx values=$([1,2]) keyTimes=$([0,.5]);}",
            'f:animate xmlns:f="urn:wrong" values=$([1,2]);',
        ):
            with self.subTest(body=body), self.assertRaises(VelaError):
                xml(body)
        with self.assertRaises(VelaError):
            compile_svg("!vela 0.3; !timeline dur=1s {svg;}")
        self.assertIsNone(
            xml('!timeline dur=5s {g xmlns="urn:test" { animate values="A;B"; }}')[0][0].get("dur")
        )

    def test_budget_seed_and_spreads(self):
        src = document("""
          const timing={samples:3,dur:"1.5s"};
          !timeline ...timing {
            for(let i=0;i<2;i++){circle 0 0 1 {animate cy ...({values:t=>Math.random()+t});}}
          }
        """)
        outputs = []
        for backend in BACKENDS:
            vm = Compiler(src, seed=22, backend=backend)
            outputs.append(vm.compile())
            self.assertEqual(vm.random_calls, 8)
            with self.assertRaises(VelaError) as error:
                compile_svg(src, backend=backend, limits=Limits(array=3))
            self.assertEqual(error.exception.details["budget"]["metric"], "array")
        self.assertEqual(outputs[0], outputs[-1])


class ProjectionQueryTests(unittest.TestCase):
    def test_camera_state_scale_and_clip(self):
        s = """
          let p;
          !space3d {
            !camera 0 0 10 near=1 far=20;
            !intrinsic 100 120 100 50;
            p=camera.project([2,1,0]);
            point 2 1 0;
          }
          g data-proj=$(JSON.stringify(p))
            data-again=$(JSON.stringify(camera.project([2,1,0])))
            data-clip=$(camera.project([0,0,9.9])===null?"yes":"no")
            data-out=$(JSON.stringify(camera.project([20,0,0])));
          !space3d { !intrinsic ortho 10 12 100 50; }
          g data-p=$(JSON.stringify(camera.project([2,1,-5])));
        """
        for backend in BACKENDS:
            root = xml(s, backend=backend)
            p = json.loads(root[1].get("data-proj"))
            self.assertEqual(p, [120, 38, 10, 10, 12, True])
            self.assertEqual(p[:2], [float(root[0].get("cx")), float(root[0].get("cy"))])
            self.assertEqual(root[1].get("data-clip"), "yes")
            self.assertEqual(root[1].get("data-again"), root[1].get("data-proj"))
            self.assertFalse(json.loads(root[1].get("data-out"))[-1])
            self.assertEqual(json.loads(root[2].get("data-p")), [120, 38, 10, 15, 12, True])

    def test_orbit_and_defaults(self):
        root = xml("""
          const P=[2,0,0];
          !timeline dur=2s samples=4 {g {
            animateTransform transform translate values=$(t=>camera.project(P,360*t).slice(0,2));
          }}
          !space3d { !orbit 360 samples=4; point $(P[0]) 0 0; }
        """)
        xy = [list(map(float, v.split())) for v in root[0][0].get("values").split(";")]
        self.assertEqual(xy[0], xy[-1])
        for v, x in zip(root[1][0].get("values").split(";"), xy):
            self.assertAlmostEqual(float(v), x[0], places=5)
        self.assertAlmostEqual(xy[0][0], 100 + 10 * math.sqrt(3))

    def test_query_restrictions(self):
        for expr in (
            "camera.project([0,1])",
            "camera.project([0,0,NaN])",
            "camera.project([1,2,3],Infinity)",
        ):
            with self.subTest(expr=expr), self.assertRaises(VelaError):
                xml("const p=" + expr + ";")
        self.assertEqual(
            xml("const camera={project:x=>x};circle 2 3 $(camera.project(4));")[0].get("r"), "4"
        )
        with self.assertRaises(VelaError):
            compile_svg("!vela 0.3;const p=camera.project([0,1,0]);svg;")


class SvgCheckTests(unittest.TestCase):
    def test_paths_and_animation(self):
        good = document("""
          path "m.5.5 1-2h3V4c0 1 2 3 4 5s1 2 3 4q0 1 2 3t1 2a3 4 5 0112.3-4z"
            transform="translate(2,3),rotate(45 20 40)" {
            animate d values="M0 0 1 1;M0 0L2 3" dur=1s;
            animate d values="M0 0;M0 0L2 3" calcMode=discrete dur=1s;
            animate d values="M0 0;M1 0;M1 0H2;M2 0H3" keyTimes="0;.5;.5;1" dur=2s;
          }
          g xmlns="urn:custom" { path d="bogus"; }
          text x="2 3" y="1 2" { !text "ab"; }
          rect 1% 2 3em 4.5px;
        """)
        self.assertEqual(compile_svg(good), compile_svg(good, strict_svg=True))

    def test_early_failure_and_context(self):
        src = document("""
          macro draw(k) {
            path "M0 0" { animate d values="M0 0L1 2;M0 0L3 NaN" dur=2s; }
          }
          circle 0 0 3;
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
            self.assertEqual((d["keyframe"], d["keyframe_count"]), (1, 2))
            self.assertEqual(d["node"]["name"], "animate")
            self.assertEqual(d["calls"][-1]["name"], "draw")
            self.assertEqual(d["bindings"], {"k": 2, "i": 0})
            self.assertEqual(
                [e["kind"] for e in events if e["kind"] != "computed"], ["syntax", "node"]
            )

    def test_malformed_geometry_and_smil(self):
        for code in (
            'path "M0 0L1";',
            'path "L0 0";',
            'path "M0 0,A1 1 0 0 1 5 6";',
            'path "M0 0A1 2 0 2 0 1 2";',
            'path "M0 0Z 3 4";',
            'path "M0 0Q1e1000 2 3 4";',
            'polygon "0 0 1";',
            "circle 0 1 -3;",
            'g transform="matrix(1,2)";',
            "circle Infinity 0 1;",
            'svg "0 0 -10 10";',
            "rect 0 1 NaN 4;",
            'animate cx values="2;;3";',
            'animate cy values="0;1" keyTimes="0;0.5;1";',
            'animate opacity values="1;2;3" keyTimes="0;1.1;1";',
            'animate x dur="-2s" values="1;2";',
            'animate x repeatCount=NaN values="1;2";',
            'animate x values="1;2" keyPoints="0;1";',
            'animate points values="0 0 1 1;0 0";',
            "!timeline fill=black {}",
            "!timeline restart=once {}",
            'animateTransform transform rotate values="0;90 10";',
            'animateTransform transform bogus values="0;90";',
            'animate d from="M0 0" to="M1 2Z";',
            'animate d values="M0 0;M1 2Z";',
            'animateMotion path="m1";',
            'animateMotion path="M0 1" keyPoints="0;2" keyTimes="0;1";',
            'animate x calcMode=spline values="0;1";',
            'animate x calcMode=spline values="0;1" keySplines="0 0 2 0";',
        ):
            with self.subTest(code=code), self.assertRaises(VelaError):
                xml(code, strict_svg=True)

    def test_3d_strict_does_not_consume_nodes(self):
        src = document("!space3d { !orbit 360 samples=8; point 1 0 2; line 3 2 1 4 3 1; }")
        for level in (0, 1, 2):
            out = compile_svg(src, optimization=level, strict_svg=True)
            self.assertIn(b"animate", out)
            self.assertEqual(out, compile_svg(src, optimization=level))

    def test_source_matching(self):
        src = document("""
          macro emit() {g {use #a id=bound; animate opacity values="1;0";}}
          defs {path "M0 0" id=a;}
          emit();
          animate href="#bound" attributeName=x values="0;20";
        """)
        vm = Compiler(src, strict_refs=True, strict_svg=True)
        vm.compile()
        m = SourceMap(vm)
        row = m.trace(m.by_id["bound"])
        self.assertEqual(row["calls"][0]["name"], "emit")
        self.assertEqual(row["references"][0]["id"], "a")
        self.assertEqual([a["line"] for a in row["animations"]], [5, 2])
        self.assertEqual(row["column"], src.splitlines()[1].index("use") + 1)


class DiagnosticTests(unittest.TestCase):
    def test_exact_limits(self):
        cases = (
            ("steps", "rect 1 2 3 4;", 4, 5),
            ("string", 'g title="👓👓";', 3, 4),
            ("string", 'const s=["👓","👓"].join("!");', 4, 5),
            ("array", "const a=[2,3];", 1, 2),
            ("allocation", "", 2, 64),
            ("depth", "function f(){return f();}f();", 2, 3),
            ("nodes", "circle;", 1, 2),
            ("output", "", 1, 6),
        )
        for backend in BACKENDS:
            for metric, body, limit, used in cases:
                with self.subTest(backend=backend, metric=metric):
                    with self.assertRaises(VelaError) as err:
                        compile_svg(
                            "!vela 0.3;svg {" + body + "}",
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

    def test_interrupted_keyframe_serialization(self):
        src = "!vela 0.3;svg{!timeline samples=2 {animate cx values=$(t=>10);}}"
        for backend in BACKENDS:
            with self.assertRaises(VelaError) as err:
                compile_svg(src, backend=backend, limits=Limits(string=4))
            d = err.exception.diagnostic(src)
            self.assertEqual(d["budget"]["used"], 5)
            self.assertEqual(d["keyframe"], 1)
            self.assertEqual(d["keyframe_time"], 0.5)

    def test_kernel_budget(self):
        src = document("!space3d { !orbit 360 samples=12; point 1 2 3;}")
        diagnostics = []
        for backend in BACKENDS:
            with self.assertRaises(VelaError) as err:
                compile_svg(src, backend=backend, backend3d=backend, limits=Limits(steps=45))
            d = err.exception.diagnostic(src)
            self.assertEqual(d["node"]["name"], "point")
            self.assertEqual(d["frame"], 10)
            self.assertEqual(d["budget"]["used"], 46)
            diagnostics.append(d)
        self.assertEqual(diagnostics[0], diagnostics[-1])

    def test_cli_diagnostics_and_preserving_output(self):
        with TemporaryDirectory() as path:
            src = Path(path) / "test.vela"
            out = Path(path) / "old.svg"
            src.write_text(document("const v=0/0;circle $v 0 1;"), encoding="utf-8")
            out.write_bytes(b"previous")
            args = ["build", str(src), "-o", str(out), "--strict-svg"]
            for extra in ([], ["--json-errors"]):
                buf = io.StringIO()
                with contextlib.redirect_stderr(buf):
                    self.assertEqual(main(args + extra), 1)
                if extra:
                    self.assertEqual(json.loads(buf.getvalue())["bindings"]["v"], "NaN")
                else:
                    self.assertIn("v=NaN", buf.getvalue())
                self.assertEqual(out.read_bytes(), b"previous")


class VectorEndpointTests(unittest.TestCase):
    def test_vector_endpoints(self):
        root = xml("""g {
          animateTransform transform rotate from=$([0,10,20]) to=$([360,10,20]) dur=1s;
          animateTransform transform translate ...({from:[1,2],by:[3,4]}) dur=1s;
          animateMotion from=$([1,2]) to=$([5,6]) dur=1s;
          animate stroke-dasharray from=$([1,2]) to=$([4,5]) dur=1s;
        }""")
        self.assertEqual(root[0][0].get("to"), "360 10 20")
        self.assertEqual(root[0][1].get("by"), "3 4")
        self.assertEqual(root[0][2].get("from"), "1 2")
        self.assertEqual(root[0][3].get("to"), "4 5")

    def test_invalid_endpoints(self):
        for body in [
            "animateTransform transform rotate from=$([1,2])",
            "animateTransform transform translate to=$([1,2,3])",
            "animateTransform transform scale by=$([1,NaN])",
            "animateMotion from=$([[1,2],[3,4]])",
            "animate opacity from=$([0,1])",
        ]:
            with self.subTest(body=body), self.assertRaises(VelaError):
                xml("g {" + body + " dur=1s;}")
