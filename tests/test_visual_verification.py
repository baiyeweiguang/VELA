"""Geometry over serialized SVG, source diagnostics and animation regressions."""

import json
import os
import unittest
from contextlib import redirect_stderr
from fractions import Fraction
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler, VelaError, format_source
from vela.__main__ import main


def scene(body, claims, size='width=200 height=120'):
    return f'!vela 0.8;\nsvg "0 0 100 60" {size} {{\n{body}\n}}\n!verify artifact {{\n{claims}\n}}'


class Geometry(unittest.TestCase):
    def prove(self, body, claims, **kwargs):
        source = format_source(scene(body, claims, **kwargs), compact=True)
        vm = Compiler(source)
        report = vm.manifest(vm.check())["verification"]["claims"]
        self.assertTrue(report)
        self.assertEqual({r["status"] for r in report}, {"proved"})

    def refuse(self, body, claims, code="E_VERIFY"):
        with self.assertRaises(VelaError) as error:
            Compiler(scene(body, claims)).check()
        self.assertEqual(error.exception.code, code, str(error.exception))
        return str(error.exception)

    def test_interval_evidence_preserves_time_units_and_direction(self):
        src = scene("""
            g id=a {rect 5 6 10 10 stroke=black stroke-width=2;}
            g id=b {circle 7 7 1;}
        """, """
            ∀ t ∈ [1,3] {
              @a*[4,5] = @b*[4,5];
              @a.painted ⊆ svg.viewport;
              10 ≤ dist(@a*[6,8], @b*[0,0]);
              ‖@a*[3,4]-@b*[0,0]‖ ≤ px(10);
            }
            ∀ t ∈ [0,2), ‖@a*[t,1]-@b*[0,0]‖ ≤ 5;
        """)
        vm = Compiler(src)
        block, varying = vm.manifest(vm.check())["verification"]["claims"]
        rows = block["interval_checks"]
        self.assertEqual([r["condition"] for r in rows], list(range(4)))
        self.assertTrue(all((r["start"],r["end"],r["end_inclusive"]) == ("1","3",True) for r in rows))
        self.assertEqual(rows[0]["bounds"]["hi"], "0")
        self.assertEqual(rows[1]["margin_lower"], {"left":"4","top":"5","right":"84","bottom":"43"})
        self.assertEqual((rows[2]["operator"], rows[2]["bounds"]["lo"]), ("≥", "10"))
        self.assertEqual((rows[3]["unit"], rows[3]["bounds"]["hi"]), ("CSS px", "10"))
        self.assertNotIn("anchors", varying["interval_checks"][0])

    def test_only_proved_leaves_bound_motion(self):
        src = scene("""
            g id=a {animateTransform transform rotate from=0 to=360 dur=1s repeatCount=indefinite;}
            g id=b {}
        """, "∀ t ∈ [0,1), ‖@a*[5,0]-@b*[1,0]‖ ≤ 6.01;")
        vm = Compiler(src)
        row = vm.manifest(vm.check())["verification"]["claims"][0]["interval_checks"][0]
        self.assertGreater(row["intervals"], 1)
        self.assertLessEqual(Fraction(row["bounds"]["lo"]), 4)
        self.assertTrue(6 <= Fraction(row["bounds"]["hi"]) <= Fraction("6.01"))
        with self.assertRaises(VelaError) as err:
            Compiler(src.replace("6.01","5.99")).check()
        self.assertNotIn("interval_checks",err.exception.details["verification"])

    def test_membership_uses_full_fill_and_respects_covering_paint(self):
        body = """
            g id=eye transform="translate(50 30) rotate(23) scale(1.1 .2)" {
              ellipse 0 0 12 8 fill=white;
              ellipse 2 0 3 5 fill=blue;
            }
        """
        visible = "∀ t ∈ [0,1), @eye*[0,0] ∈ @eye.visible;"
        self.prove(body, visible)
        self.refuse(body+"rect 40 20 20 20;", visible)
        self.refuse(body, "∀ t ∈ [0,1), @eye*[20,0] ∈ @eye.painted;")
        # An outer box alone cannot establish membership at a corner.
        self.refuse("ellipse 50 30 12 8 id=e;", "[61,37] ∈ @e(0).painted;", "E_VERIFY_UNKNOWN")
        self.refuse("ellipse 50 30 12 8 id=e fill=none stroke=red;",
                    "[50,30] ∈ @e(0).painted;", "E_VERIFY_UNKNOWN")
        # An uncertain sibling cannot hide a positive membership witness.
        for order in [True,False]:
            parts = ["ellipse 50 30 12 8;", "rect 60 35 4 4;"]
            self.prove("g id=e {"+"".join(parts if order else parts[::-1])+"}",
                       "[61,37] ∈ @e(0).painted; [61,37] ∈ @e(0).visible;")

    def test_round_arc_uses_sweep_and_pen(self):
        arc = 'path "M30 30a20 20 0 0 1 40 0" fill=none stroke=red stroke-linecap=round stroke-width=4 id=arc;'
        self.prove(arc, """
          [50,8] ∈ @arc(0).painted;
          [50,50] ∉ @arc(0).painted;
          [50,30] ∉ @arc(0).painted;
          [29,30] ∈ @arc(0).painted;
          dist(@arc(0).painted,[50,30]) = 18;
        """)
        self.refuse(arc.replace("0 0 1","0 0 0"),"[50,8] ∈ @arc(0).painted;")
        major = arc.replace("a20 20 0 0 1 40 0", "A20 20 0 1 1 50 50")
        self.prove(major, "[70,30] ∈ @arc(0).painted; [30,50] ∉ @arc(0).painted;")
        for unsupported in [arc.replace("a20 20","a20 15"),arc.replace("round","butt"),
                            arc.replace("fill=none","fill=red"),arc.replace("40 0","41 0")]:
            self.refuse(unsupported,"[50,8] ∈ @arc(0).painted;", "E_VERIFY_UNKNOWN")

    def test_disk_dependencies_and_exact_gap(self):
        body = """
          title {|Other geometry|}
          rect 0 0 100 60;
          g { path "M0 0 L90 50"; }
          g transform="translate(10 10) scale(2)" {
            circle 5 5 2 id=a {
              animate cx values="5;5;20;5;5" keyTimes="0;.011;.016;.021;1" dur=1s repeatCount=indefinite;
            }
          }
          circle 50 20 3 id=b;
        """
        self.prove(body, """
            @a.r = 4;
            @a(0).center = [20,20];
            dist(@a(0),@b(0)) > px(45);
        """)
        self.assertIn("0.016", self.refuse(body, "∀ t ∈ [0,1), @a ∩ @b = ∅;"))
        self.refuse(body.replace("scale(2)", "scale(1 2)"), "@a.r = 4;", "E_VERIFY_UNKNOWN")

    def test_open_morph_and_correlated_anchor(self):
        body = """
          g transform="translate(10 5)" {
            path "M1 1l2 3" id=cable {
              animate d values="M1 1l2 3;M1 1l5 3;M1 1l2 3" keyTimes="0;.47;1" dur=10s repeatCount=indefinite;
            }
            g id=pin {
              animateTransform transform translate values="3 4;6 4;3 4" keyTimes="0;.47;1" dur=10s repeatCount=indefinite;
            }
          }
        """
        claim = """∀ t ∈ [0,10) {
            @cable.start = [11,6];
            ‖@cable.end - @pin*[0,0]‖ ≤ .01;
            @cable.end = @pin*[0,0];
            dist(@pin*[0,0],@cable.end) = 0;
        }"""
        self.prove(body, claim, size="")
        self.assertIn("4.7", self.refuse(body.replace("l5 3", "l5 4"), claim))
        self.refuse(body.replace("l5 3", "L6 4"), claim, "E_VERIFY_UNKNOWN")

    def test_line_polyline_arc_and_reset(self):
        self.prove("""
            line 10 0 0 40 id=a {
              animate x2 from=0 to=20 dur=2s repeatCount=indefinite;
            }
            polyline "1,2 3,4 8,9" id=b;
            path "M1 2h5v4a7 6 0 0 1 2 3" id=c;
        """, """
            @a(2⁻).end = [20,40];
            @a(2).end = [0,40];
            @b(0).start = @c(0).start;
            @b(0).end = @c(0).end;
        """)
        for path in ["M1 2L3 4Z", "M1 2L3 4M5 6L7 8"]:
            self.refuse(f'path "{path}" id=a;', "@a(0).start = [1,2];", "E_VERIFY_UNKNOWN")

    def test_spline_time_inversion_and_shared_motion(self):
        body = """
          g id=p {
            animateTransform transform translate values="0 0;20 0;40 0"
              calcMode=spline keySplines=".25 0 .75 0;.5 1 .8 1" dur=2s repeatCount=indefinite;
            rect 10 10 12 8 rx=3 id=car;
          }
          path "M0 0L0 0" id=lead {
            animate d values="M0 0L0 0;M0 0L20 0;M0 0L40 0"
              calcMode=spline keySplines=".25 0 .75 0;.5 1 .8 1" dur=2s repeatCount=indefinite;
          }
          line 0 0 0 4 id=bar {
            animate x2 values="0;20;40" calcMode=spline keySplines=".25 0 .75 0;.5 1 .8 1"
              dur=2s repeatCount=indefinite;
          }
        """
        # The first interval has y(u)=u³, x(.5)=.5, x(.25)=.2265625.
        self.prove(body, """
            @p(.5)*[0,0] = [2.5,0];
            @lead(.2265625).end = [.3125,0];
            @bar(.5).end = [2.5,4];
            @p(2⁻)*[0,0] = [40,0];
            @p(2)*[0,0] = [0,0];
            ∀ t ∈ [0,2) {
                @car.painted ⊆ svg.viewport;
                ‖@lead.end-@p*[0,0]‖ = 0;
            }
            ‖@p(.3)*[0,0]-[.646,0]‖ < .1;
            ‖@lead(.3).end-[.646,0]‖ < .1;
            ‖@p(.3)-@p(0)‖ ≤ 1;
            ‖@lead(.3)-@lead(0)‖ ≤ 1;
            @p(.3) = @p(2.3);
            @p′(.3) = @p′(2.3);
            @lead(.3) = @lead(2.3);
            @lead′(.3) = @lead′(2.3);
        """)
        self.refuse(body, "@p(.5)*[0,0] = [10,0];")
        self.refuse(body, "‖@lead(.3)-@lead(0)‖ ≤ .2;")
        # Different inputs can fall inside the same inverse bracket.
        for target in ("lead", "p"):
            self.refuse(body, f"@{target}(.3) = @{target}(.300000000000001);", "E_VERIFY_UNKNOWN")
        # Identical knots on independent clocks must not cancel.
        changed = body.replace(".25 0 .75 0", ".25 1 .75 1", 1)
        self.refuse(changed, "∀ t ∈ [0,2), ‖@lead.end-@p*[0,0]‖ ≤ .1;")

    def test_one_sided_spline_velocity_and_degenerate_tangents(self):
        body = """
          g id=drive {
            animateTransform transform rotate values="0 20 10;90 20 10;360 20 10"
              keyTimes="0;.25;1" calcMode=spline keySplines=".25 0 .75 .5;.25 .5 .75 1"
              dur=2s repeatCount=indefinite;
            rect 1 1 30 12 rx=4;
          }
          rect 0 0 12 8 id=box {
            animate x values="0;10;0" calcMode=spline keySplines="0 0 .5 .25;.5 .75 1 1"
              dur=2s repeatCount=indefinite;
          }
        """
        self.prove(body, """
            @drive(0) = @drive(2⁻);
            @drive′(0) = @drive′(2⁻);
            @drive′(.5⁻) = @drive′(.5);
            svg(0) = svg(2⁻);
            ‖@box′(0)-@box′(2⁻)‖ ≤ 10;
        """)
        self.refuse(body, "‖@box′(0)-@box′(2⁻)‖ ≤ 9.99;")
        self.refuse(body.replace(".25 .5 .75 1", ".25 .25 .75 1"),
                    "@drive′(.5⁻) = @drive′(.5);")
        singular = body.replace(".25 0 .75 .5", "0 .5 .75 .5")
        self.prove(singular, "@drive(0) = @drive(2⁻);")
        self.refuse(singular, "@drive′(0) = @drive′(2⁻);", "E_VERIFY_UNKNOWN")

    def test_rounded_rectangle_uses_arcs_for_bounds_and_witnesses(self):
        body = """
          rect 0 0 20 20 id=tile rx=5 {
            animateTransform transform rotate from=0 to=180 dur=1s repeatCount=indefinite;
          }
        """
        # Farthest displacement is 2*(15√2+5). Straight edge endpoints
        # only reach 50, and the absent square corner would reach 40√2.
        self.prove(body, "‖@tile(0)-@tile(1⁻)‖ ≤ 52.5;")
        with self.assertRaises(VelaError) as error:
            Compiler(scene(body, "‖@tile(0)-@tile(1⁻)‖ ≤ 52;")).check()
        self.assertEqual(error.exception.code, "E_VERIFY")
        failure = error.exception.details["verification"]["witness"]["comparison"]
        x, y = map(float, failure["local_points"][0])
        self.assertAlmostEqual((x-15)**2+(y-15)**2, 25)
        self.assertGreater(4*(x*x+y*y), 52**2)
        self.assertTrue(0 < float(failure["parameter"]) < 1)
        # A radius supplied on only one axis is copied before clamping.
        self.prove(body.replace("rx=5", "ry=25"), "‖@tile(0)-@tile(1⁻)‖ ≤ 48.3;")
        self.refuse(body.replace("rx=5", "ry=25"), "‖@tile(0)-@tile(1⁻)‖ ≤ 48;")

    def test_corner_radius_clamp_has_one_sided_rates(self):
        body = """
            rect 0 0 20 30 rx=5 ry=3 id=box {
              animate rx from=5 to=15 dur=2s repeatCount=indefinite;
            }
        """
        self.prove(body, "@box(1) = @box(2⁻); @box′(1) = @box′(2⁻);")
        self.refuse(body, "@box′(1⁻) = @box′(1);")

    def test_touching_is_not_empty_and_complement_is_planar(self):
        self.prove("rect 1 2 10 8 id=a; rect 11 2 10 8 id=b;", """
            ∀ t ∈ [0,1) {
                @a ∪ @b ⊂ svg.viewport;
                @a ∩ @b ≠ ∅;
                [11,4] ∉ @a ∖ @b;
                [5,5] ∈ @a ∖ @b;
                [200,4] ∈ @aᶜ;
                svg.viewport ∖ @a = svg.viewport ∩ @aᶜ;
                svg.viewport ⊃ @a;
                @a ∪ @b ⊇ @b;
                area(@a ∪ @b) = 160;
                area(@a ∩ @b) = 0;
                area(svg.viewport ∖ @b) = 5920;
            }
        """)
        self.refuse("rect 1 2 10 8 id=a; rect 11 2 10 8 id=b;", "@a(0) ∩ @b(0) = ∅;")

    def test_segments_and_polygon_instead_of_box_intersection(self):
        self.prove("""
            path "M0 0H10V10Z" id=triangle;
            circle 1 9 1 id=dot;
            line 0 10 10 0 id=slash;
            line 0 0 10 10 id=diagonal;
        """, """
            ∀ t ∈ [0,1) {
                [8,2] ∈ @triangle;
                [1,9] ∉ @triangle;
                @triangle ∩ @dot = ∅;
                dist(@triangle,@dot) > 4;
                dist(@slash,@diagonal) = 0;
                dist([0,10],@diagonal) ≥ px(14);
                dist([1,2],[4,6]) = 5;
            }
        """)

    def test_paint_inherits_and_precedes_clipping(self):
        body = """
            defs {clipPath id=c {rect 0 0 100 60;} rect 1 2 8 10 id=tile;}
            g id=a stroke=red stroke-width=4 clip-path="url(#c)" {use #tile;}
        """
        self.prove(body, "@a(0) ⊆ svg.viewport;")
        self.refuse(body, "@a(0).painted ⊆ svg.viewport;")
        self.prove(body.replace("use #tile;", "use #tile x=5;"), "@a(0).painted ⊆ svg.viewport;")
        self.prove("rect 0 0 10 10 id=a opacity=0;", "@a(0).painted = ∅; @a(0) ≠ ∅;")
        self.prove("rect -20 0 10 10 id=a;", "@a(0) ⊆ svg.viewport;", size="width=200 height=60")

    def test_motion_contact_and_conservative_bounds(self):
        body = """
            rect 0 0 8 8 id=a {
                animate x values="0;60;0" dur=1s repeatCount=indefinite;
            }
            circle 35 4 2 id=b;
        """
        self.prove(body, "∀ t ∈ [0,1), @a ⊆ svg.viewport;")
        self.refuse(body, "∀ t ∈ [0,1), @a ∩ @b = ∅;")
        curve = 'path "M0 10 Q50 -1 90 10" id=a;'
        self.prove(curve, "@a(0) ⊆ svg.viewport;")
        self.refuse(curve.replace("-1","-12"), "@a(0) ⊆ svg.viewport;")
        self.prove(curve.replace("-1","1"), "@a(0) ⊆ svg.viewport;")
        self.refuse('text 0 0 id=a {|word|}', "@a(0).painted ⊆ svg.viewport;", "E_VERIFY_UNKNOWN")

    def test_paint_classes_do_not_move_geometry(self):
        body = """
            style {|.v1{fill:#123;stroke:none;stroke-width:.64}|}
            rect 0 0 100 60 class=v1 id=frame;
            circle 5 6 2 id=a class=v1;
        """
        self.prove(body, "@a(0) ⊆ @frame(0); @a(0).center = [5,6];")
        self.refuse(body, "@frame(0).painted ⊆ svg.viewport;", "E_VERIFY_UNKNOWN")
        self.refuse(body.replace("stroke:none", "x:42px"), "@a(0).x = 5;", "E_VERIFY_UNKNOWN")

    def test_moving_container_and_invalid_endpoint_time(self):
        body = """
            g {
                animateTransform transform translate values="0 0;40 0;0 0" dur=2s repeatCount=indefinite;
                rect 0 0 40 40 id=panel;
                circle 20 20 3 id=lamp;
            }
        """
        self.prove(body, "∀ t ∈ [0,2), @lamp ⊆ @panel;")
        self.refuse(body.replace("20 20 3", "39 20 3"), "∀ t ∈ [0,2), @lamp ⊆ @panel;")
        line = 'line 0 0 1 2 id=x {animate x2 values="1;2" dur=2s repeatCount=indefinite;}'
        self.refuse(line, "@x(-1⁻).end = [1,2];", "E_VERIFY_UNKNOWN")

    def test_gap_at_a_knot_and_overlapping_disks(self):
        body = """
            circle 20 15 3 id=a {
                animate cx values="20;40;20" keyTimes="0;.43;1" dur=1s repeatCount=indefinite;
            }
            circle 50 15 2 id=b;
        """
        self.prove(body, "∀ t ∈ [0,1), dist(@a,@b) ≥ 5;")
        self.refuse(body, "∀ t ∈ [0,1), dist(@a,@b) > 5;")
        self.prove(body.replace("50 15", "40 15"), "∀ t ∈ [0,1), dist(@a,@b) ≥ 0;")

    def test_styles_or_cross_target_animations_cannot_be_ignored(self):
        for sibling in ['style {|#a{transform:translate(20px)}|}',
                        'animate cx href="#a" values="2;8" dur=1s repeatCount=indefinite;']:
            self.refuse("circle 2 3 1 id=a; "+sibling, "@a(0).x = 2;", "E_VERIFY_UNKNOWN")


class DiagnosticCLI(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.scene = self.root / "sample.vela"

    def check(self, src, *options, ok=True):
        self.scene.write_text(src, encoding="utf-8")
        with redirect_stderr(StringIO()) as out:
            status = main(["check", str(self.scene), "--json-errors", *options])
        self.assertEqual(status == 0, ok, out.getvalue())
        return json.loads(out.getvalue()) if out.getvalue() else {}

    def test_contract_verdict_needs_no_external_interpreter(self):
        with patch.dict(os.environ, VELA_PYTHON=str(self.root / "missing")):
            source = scene("rect 1 1 2 2 id=a;", "@a(0) ⊆ svg.viewport;")
            self.assertEqual(self.check(source), {})
            bad = source.replace("⊆", "⊇")
            self.assertEqual(self.check(bad, ok=False)["code"], "E_VERIFY")

    def test_gradient_witness_locates_shape_and_inherited_paint(self):
        src = scene("""
            defs {
              linearGradient id=base gradientUnits=userSpaceOnUse x1=0 x2=100 {
                stop 0 red; stop 1 blue;
              }
              linearGradient id=g href="#base";
            }
            rect 0 10 20 20 id=a fill="url(#g)" {
              animate x values="0;60" dur=1s repeatCount=indefinite;
              animateTransform transform translate values="60 0;0 0" dur=1s repeatCount=indefinite;
            }
        """, "@a(0) ≈ @a(1⁻);")
        report = self.check(src, ok=False)
        self.assertEqual(report["code"], "E_VERIFY")
        witness = report["verification"]["witness"]
        self.assertEqual({s["id"] for s in witness["sources"]}, {"a", "g", "base"})
        cmp = witness["comparison"]
        self.assertEqual(cmp["points"], [["70", "20"], ["70", "20"]])
        self.assertEqual(cmp["values"], ["0.9", "0.3"])
        self.assertEqual(cmp["times"], ["0", "1⁻"])

    def test_scalar_diagnostic_retains_sub_ulp_difference(self):
        src = "!vela 0.8; const T=8, cadence=T/6; svg{} !verify { T=6*cadence; }"
        data = self.check(src, ok=False)["verification"]["witness"]["comparison"]
        self.assertEqual(data["right"], "7.9999999999999998")
        self.assertEqual(Fraction(data["left"])-Fraction(data["right"]), Fraction(data["difference"]))
        with redirect_stderr(StringIO()) as log:
            self.assertEqual(main(["check", str(self.scene)]), 1)
        self.assertIn("8 vs 7.9999999999999998 · |Δ| 0.0000000000000002", log.getvalue())
        self.assertEqual(self.check(src.replace("T/6", "T/10").replace("6*cadence","10*cadence")), {})
        # The exact fraction must survive binary64 underflow as well.
        data = self.check(src.replace("T=6*cadence", "0=1e-400"), ok=False)
        comparison = data["verification"]["witness"]["comparison"]
        self.assertEqual(Fraction(comparison["difference"]), Fraction(1,10**400))
        self.assertNotEqual(comparison["left"], comparison["right"])

    def test_normal_check_summarizes_proof_without_browser(self):
        src = scene("g id=a {} g id=b {}", "∀ t ∈ [0,2), ‖@a*[3,4]-@b*[0,0]‖ ≤ 6;")
        self.scene.write_text(src, encoding="utf-8")
        with patch.dict(os.environ, VELA_PYTHON="missing"), redirect_stderr(StringIO()) as log:
            self.assertEqual(main(["check",str(self.scene)]), 0)
        self.assertIn("continuous [0, 2) s", log.getvalue())
        self.assertIn("anchor distance ≤ 6 user units · bound 5", log.getvalue())
        self.assertEqual(self.check(src), {})

    def test_unknown_sample_never_replaces_a_proof(self):
        src = scene("""
            g id=spin {
              animateTransform transform rotate from=0 to=360 dur=1s repeatCount=indefinite;
              circle 1 0 1;
            }
        """, "∀ t ∈ [0,1), ‖@spin*[1,0]‖ ≤ 1;")
        err = self.check(src, ok=False)
        self.assertEqual(err["code"], "E_VERIFY_UNKNOWN")
        self.assertNotIn("witness", err["verification"])
        diag = err["verification"]["diagnostic"]
        self.assertEqual(diag["sample"]["evidence"], "sampled")
        self.assertEqual(diag["sources"][0]["id"], "spin")

    def test_concise_source_diagnostic(self):
        src = scene("rect 1 1 3 3 id=a; rect 2 2 3 3 id=b;", "∀ t ∈ [0,1), @a ∩ @b = ∅;")
        self.scene.write_text(src, encoding="utf-8")
        with redirect_stderr(StringIO()) as out:
            self.assertEqual(main(["check", str(self.scene)]), 1)
        msg = out.getvalue()
        for expected in ("E_VERIFY", "0.5s", "#a:3", "#b:3", "@a ∩ @b"):
            self.assertIn(expected, msg)
        self.assertNotIn("offset", msg)
        self.assertNotIn("proof_key", msg)

    def test_failed_speed_shows_an_actual_pair_in_root_coordinates(self):
        src = scene("""
          g id=drive {
            animateTransform transform translate values="0 0;2.999 0;6 0" dur=2s repeatCount=indefinite;
            rect 1 2 3 4;
          }
        """, "@drive′(0) = @drive′(2⁻);")
        data = self.check(src, ok=False)["verification"]["witness"]["comparison"]
        self.assertEqual(data["values"][0][0]["lo"], "2999/1000")
        self.assertEqual(data["error"]["hi"], "1/500")
        with redirect_stderr(StringIO()) as out:
            self.assertEqual(main(["check", str(self.scene)]), 1)
        for expected in ("velocity [2.999, 0] vs [3.001, 0]", "local [1, 2]", "Δ 0.002", "limit 0"):
            self.assertIn(expected, out.getvalue())
        self.assertNotIn("2999/1000", out.getvalue())

    def test_visible_and_composited_frames_round_trip(self):
        src = scene("""
            rect 0 0 100 60 id=background;
            rect 0 0 20 20 id=cover { animate x values="0;60;0" dur=2s repeatCount=indefinite; }
        """, "∀ t ∈ [0,2) { let A = @background.visible; [15,50] ∈ A; } svg(0) ≈ svg(2⁻);")
        self.check(format_source(src, compact=True))
        altered = src.replace("0;60;0", "0;60;20").replace("id=cover", "id=cover fill=red")
        comparison = self.check(altered, ok=False)["verification"]["witness"]["comparison"]
        self.assertEqual(comparison["attribute"], "composite")
        self.assertEqual(comparison["times"], ["0", "2⁻"])
        self.assertIn("#cover", comparison["sources"])

    def test_only_the_failing_condition_is_printed(self):
        src = scene("rect 1 1 3 3 id=a; rect 2 2 3 3 id=b;", """∀ t ∈ [0,1) {
            let box = @a;
            box ⊆ svg.viewport;
            // Semicolons in comments do not split conditions ;
            box ∩ @b = ∅;
            @b ⊆ svg.viewport;
        }""")
        err = self.check(src, ok=False)
        self.assertEqual(err["line"], 10)
        report = err["verification"]
        self.assertIn("svg.viewport", report["claim"])
        self.assertEqual(report["condition"]["text"], "box ∩ @b = ∅")
        self.assertEqual(report["condition"]["source"]["line"], 10)
        with redirect_stderr(StringIO()) as out:
            self.assertEqual(main(["check", str(self.scene)]), 1)
        self.assertIn("box ∩ @b = ∅", out.getvalue())
        self.assertNotIn("svg.viewport", out.getvalue())


class PelicanRegression(unittest.TestCase):
    fixtures = Path(__file__).parent / "fixtures/verification"
    source = (fixtures / "saltwind.vela").read_text(encoding="utf-8")
    tandem = (fixtures / "tandem.vela").read_text(encoding="utf-8")
    express = (fixtures / "express.vela").read_text(encoding="utf-8")
    tailwind = (fixtures / "tailwind.vela").read_text(encoding="utf-8")
    trade = (fixtures / "tradewinds.vela").read_text(encoding="utf-8")
    matinee = (fixtures / "matinee.vela").read_text(encoding="utf-8")

    def test_matinee_ribbons_clipping_and_composited_seam(self):
        vm = Compiler(self.matinee)
        claims = vm.manifest(vm.check())["verification"]["claims"]
        self.assertEqual(len(claims), 11)
        self.assertTrue(all(c["status"] == "proved" for c in claims))
        frame = claims[-2]["state_checks"][0]
        self.assertEqual(frame["method"], "identical_translated_layers")
        self.assertEqual(frame["scrolling_groups"], 10)
        self.assertEqual(frame["max_difference"], "0")
        checks = claims[-1]["interval_checks"]
        self.assertEqual(len(checks), 8)
        self.assertTrue(all((r["start"], r["end"]) == ("0", "12") for r in checks))
        self.assertEqual([r["objects"] for r in checks if r["kind"] == "visible_subset"],
                         [["shortBand", "shortRibbon"], ["longBand", "longRibbon"],
                          ["loaves", "aboveBottom"]])

    def test_matinee_faults_replay_on_the_delivered_svg(self):
        scene = self.matinee.split("!verify")[0]
        for name, change, claim in [
            ("shortBand", ("p(start+39,3)", "p(start+39,-6)"),
             "∀ t ∈ [0,cycle), @shortBand ⊆ @shortRibbon"),
            ("loaves", (' clip-path="url(#bread)"', ''),
             "∀ t ∈ [0,cycle), @loaves.visible ⊆ @aboveBottom"),
            ("sand", ("Number((171*TAU).toFixed(12))", "171*TAU"), "svg(0) ≈ svg(cycle⁻)"),
        ]:
            with self.subTest(name=name):
                src = scene.replace(*change) + "!verify artifact { " + claim + "; }"
                with self.assertRaises(VelaError) as err:
                    Compiler(src).check()
                self.assertEqual(err.exception.code, "E_VERIFY")
                w = err.exception.details["verification"]["witness"]
                self.assertIn(name, [s["id"] for s in w["sources"]])
                if name == "sand":
                    c = w["comparison"]
                    self.assertEqual(c["tile_offset_delta"], ["0.0000000000001", "0"])
                    self.assertEqual(c["point"], ["1422.42468752770925", "1047.5"])
                    self.assertEqual(c["channel"], "g")
                    self.assertAlmostEqual(float(c["difference"]), 33 / 255)
                else:
                    self.assertTrue(0 <= float(w["t"]) < 12)

    def test_tradewinds_full_poses_and_visible_stripes(self):
        vm = Compiler(self.trade)
        claims = vm.manifest(vm.check())["verification"]["claims"]
        self.assertEqual(len(claims), 4)
        self.assertTrue(all(c["status"] == "proved" for c in claims))
        self.assertEqual([c["state_checks"][0]["object"] for c in claims[1:]],
                         ["body", "crank", "nestling"])
        rows = claims[0]["interval_checks"]
        self.assertEqual(len(rows), 8)
        self.assertTrue(all(r["start"] == "0" and r["end"] == "7.2" for r in rows))
        self.assertEqual(rows[4]["kind"], "visible_subset")
        self.assertEqual(rows[5]["kind"], "visible_nonempty")
        self.assertEqual(rows[4]["objects"], ["stripes", "scarf"])
        self.assertIn("stripes", rows[5]["objects"])
        self.assertGreaterEqual(Fraction(rows[6]["margin_lower"]), 0)

    def test_tradewinds_artifact_faults(self):
        scene = self.trade.split("!verify")[0]
        for name, body, claim in [
            ("stripes", scene.replace(' clip-path="url(#cloth)"', ''), "@stripes.visible ⊆ @scarf"),
            ("stripes", scene.replace('creel(); dune();', 'creel(); dune(); rect 20 0 500 400;'),
             "@stripes.visible ≠ ∅"),
            ("bill", scene, "dist(@bill,@tuft) ≥ 21.6"),
        ]:
            with self.subTest(claim=claim):
                src = body + "!verify artifact { ∀ t ∈ [0,T), " + claim + "; }"
                with self.assertRaises(VelaError) as err:
                    Compiler(src).check()
                self.assertEqual(err.exception.code, "E_VERIFY")
                w = err.exception.details["verification"]["witness"]
                self.assertIn(name, [s["id"] for s in w["sources"]])
                self.assertTrue(0 <= float(w["t"]) < 7.2)
                if name == "bill":
                    c = w["comparison"]
                    self.assertGreater(Fraction(c["violation_lower"]), 0)
                    self.assertEqual(w["time_exact"], c["closest"]["time"])
                    lo, hi = (Fraction(c["closest"]["distance"][k]) for k in ("lo","hi"))
                    self.assertLessEqual(lo, hi)
                    self.assertLess(hi, Fraction("21.6"))
                    self.assertLess(hi-lo, Fraction(".2"))
                    self.assertEqual(len(c["closest"]["points"]), 2)
        broken = scene.replace('dur=$T begin=$(small?-.75:0)', 'dur=$(small?8.8:T) begin=$(small?.6:0)')
        with self.assertRaises(VelaError) as err:
            Compiler(broken + "!verify artifact { @nestling(0) ≈ @nestling(T⁻); }").check()
        self.assertEqual(err.exception.code, "E_VERIFY")

    def test_tailwind_full_duration_and_faults(self):
        vm = Compiler(self.tailwind)
        claims = vm.manifest(vm.check())["verification"]["claims"]
        self.assertEqual(len(claims), 21)
        self.assertTrue(all(c["status"] == "proved" for c in claims))
        rows = [v for c in claims for v in c.get("interval_checks", [])]
        for row in rows:
            self.assertEqual((row["start"], row["end"], row["end_inclusive"]), ("0", "8", False))
        cap = next(v for v in rows if v["kind"] == "painted_in_viewport")
        self.assertEqual(cap["objects"], ["skipper"])
        self.assertGreater(float(cap["margin_lower"]["top"]), 24)
        anchors = [v for v in rows if v["kind"] == "anchor_distance"]
        self.assertEqual(len(anchors), 7)
        for row in anchors:
            self.assertLess(Fraction(row["bounds"]["hi"]), Fraction(row["limit"]))
        self.assertEqual(sum(v["kind"] == "point_visible" for v in rows), 3)
        self.assertEqual(sum(v["kind"] == "point_in_paint" for v in rows), 2)
        gaps = [v for v in rows if v["kind"] == "distance"]
        self.assertEqual(len(gaps), 2)
        self.assertTrue(all(Fraction(v["bounds"]["lo"]) > 1 for v in gaps))
        for original, changed, target in [
            ("g id=skipper ...outline", 'g id=skipper transform="translate(0 -120)" ...outline', "skipper"),
            ('starboard-thigh")*[157,0]', 'starboard-thigh")*[158,0]', "starboard-thigh"),
        ]:
            with self.subTest(target=target), self.assertRaises(VelaError) as err:
                Compiler(self.tailwind.replace(original, changed)).check()
            self.assertEqual(err.exception.code, "E_VERIFY")
            witness = err.exception.details["verification"]["witness"]
            self.assertIn(target, witness["objects"])
            self.assertIn("t",witness)

    def test_tailwind_original_toe_touches_actual_fender_stroke(self):
        body = self.tailwind.split("!verify")[0].replace("Q64 -21 54 -9", "Q68 -21 54 -9")
        for side,t in [("port",.5), ("starboard",1.1875)]:
            src = body+f'!verify artifact {{ ∀ t ∈ [0,T), @("{side}-sole").painted ∩ @fender.painted = ∅; }}'
            with self.subTest(side=side), self.assertRaises(VelaError) as err:
                Compiler(src).check()
            self.assertEqual(err.exception.code, "E_VERIFY")
            witness = err.exception.details["verification"]["witness"]
            self.assertEqual(witness["objects"],[side+"-sole","fender"])
            # A replayed knot can precede the old bisection witness. Check
            # both the reported instant and the original regression time.
            for at in [witness["t"], t]:
                verify = f'@("{side}-sole")({at}).painted ∩ @fender({at}).painted ≠ ∅;'
                Compiler(body + "!verify artifact {" + verify + "}").check()

    def test_express_spline_head_and_rounded_pedals(self):
        vm = Compiler(self.express)
        claims = vm.manifest(vm.check())["verification"]["claims"]
        self.assertEqual(len(claims), 13)
        self.assertEqual(claims[0]["claim"].count(";"), 4)
        self.assertTrue(all(c["status"] == "proved" for c in claims))
        body = self.express.split("!verify artifact")[0]
        for old, new, target in [
            ("1.6 742 335;0 742 335", "1.6 742 335;2 742 335", "head"),
            ("fix(k.toe-a-360*i/n)", "fix(k.toe-a-357*i/n)", "otherPedal"),
        ]:
            with self.subTest(target=target):
                self.assertIn(old, body)
                source = body.replace(old, new) + f"!verify artifact {{ @{target}(0) ≈ @{target}(T⁻); }}"
                with self.assertRaises(VelaError) as error:
                    Compiler(source).check()
                self.assertEqual(error.exception.code, "E_VERIFY")
                detail = error.exception.details["verification"]["witness"]["comparison"]
                self.assertEqual(detail["object"], target)
                self.assertEqual(detail["times"], ["0", "8⁻"])
                if target == "otherPedal":
                    self.assertIn("/rect[", detail["element"])

    def test_tandem_painted_head_and_pedal_connections(self):
        vm = Compiler(self.tandem)
        report = vm.manifest(vm.check())["verification"]["claims"]
        self.assertEqual(len(report), 11)
        self.assertTrue(all(c["status"] == "proved" for c in report))
        self.assertIn("∀ t ∈ [0,loop), @watch.painted ⊆ svg.viewport", [c["claim"] for c in report])
        self.assertEqual(report[-1]["claim"].count(";"), 4)

    def test_painted_cap_under_pompom_and_visible_bell(self):
        bell = self.tandem.split("!verify artifact")[0]
        claim = "!verify artifact { ∀ t ∈ [0,loop), [900,448] ∈ @bell.visible; }"
        Compiler(bell + claim).check()
        with self.assertRaises(VelaError) as error:
            Compiler(bell.rsplit("}", 1)[0] + "rect 892 438 24 24 id=cover; }" + claim).check()
        self.assertEqual(error.exception.code, "E_VERIFY")
        cap = self.source.split("!verify artifact")[0]
        # The red pompom hides the upper crown. Both points lie inside the hat.
        Compiler(cap + """!verify artifact {
            [1145,362] ∈ @cap(0).visible;
            [1132,357] ∈ @cap(0).painted;
            [1132,357] ∉ @cap(0).visible;
        }""").check()

    def test_tandem_gradient_hat_stroke_can_leave_the_frame(self):
        scene = self.tandem.split("!verify artifact")[0]
        hat = 'fill="url(#hat)" ...pen'
        self.assertIn(hat, scene)
        scene = scene.replace(hat, hat + " stroke-width=160")
        claim = "!verify artifact { ∀ t ∈ [0,loop), @watch.painted ⊆ svg.viewport; }"
        Compiler(scene + claim.replace(".painted", "")).check()
        with self.assertRaises(VelaError) as error:
            Compiler(scene + claim).check()
        self.assertEqual(error.exception.code, "E_VERIFY")
        witness = error.exception.details["verification"]["witness"]
        self.assertEqual(witness["objects"], ["watch"])
        self.assertTrue(0 <= float(witness["t"]) < 8)

    def test_entire_animation_and_joint_contact(self):
        vm = Compiler(self.source)
        report = vm.manifest(vm.check())["verification"]["claims"]
        self.assertEqual(len(report), 11)  # ten seams/anchors plus the block of 12 region checks
        self.assertTrue(all(c["status"] == "proved" for c in report))
        self.assertEqual(report[-1]["claim"].count(";"), 12)

    def test_independent_defects_have_a_replayable_time_and_origin(self):
        source = self.source.split("!verify")[0]
        for target, offset, claim in [
            ("fishCap", "0 -75", "@bill ∩ @fishCap = ∅"),
            ("grip", "-600 0", "@wing ∩ @grip ≠ ∅"),
            ("scarf", "-500 0", "@scarf.painted ⊆ svg.viewport"),
        ]:
            with self.subTest(target=target):
                changed = source.replace(f"g id={target} {{", f'g id={target} transform="translate({offset})" {{')
                self.assertNotEqual(source, changed)
                with self.assertRaises(VelaError) as e:
                    Compiler(changed + "!verify artifact {∀ t ∈ [0,loop), " + claim + ";}").check()
                self.assertEqual(e.exception.code, "E_VERIFY")
                witness = e.exception.details["verification"]["witness"]
                self.assertTrue(0 <= float(witness["t"]) < 8)
                self.assertIn(target, [s["id"] for s in witness["sources"]])
