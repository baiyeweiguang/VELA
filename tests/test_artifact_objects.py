"""Mathematical observations of delivered SVG and WAV data."""

import unittest

from vela import Compiler, VelaError, format_source


SCENE = """!vela 0.8;
const T=2, a=2, C=[50,50];
svg "0 0 100 100" width=200 height=200 {
  circle 20 50 $a id=a {
    animate cx values="20;60" dur=2s repeatCount=indefinite;
  }
  circle 50 50 3 id=b;
  circle 50 50 32 id=sky;
}
"""


class ArtifactObjects(unittest.TestCase):
    def check(self, claims, scene=SCENE):
        src = scene + "!verify artifact {" + claims + "}"
        vm = Compiler(format_source(src, compact=True), optimization=2)
        report = vm.manifest(vm.check())["verification"]["claims"]
        self.assertTrue(report)
        for claim in report:
            self.assertEqual(claim["status"], "proved")

    def failure(self, claim, code="E_VERIFY"):
        with self.assertRaises(VelaError) as error:
            Compiler(SCENE + "!verify artifact {" + claim + "}").check()
        self.assertEqual(error.exception.code, code)

    def test_block_and_cycle_boundary(self):
        self.check("""
            @a.r = a;
            @a.x(T) = 20;
            @a.center(T⁻) = [60,50];
            ∀ t ∈ [0,T) {
                let A = @a.center(t);
                ‖A-C‖ ≤ 30;
                ‖A-[62,50]‖ > 2;
                @a(t) ⊆ @sky(t);
                C ∈ @b(t);
            }
        """)

    def test_interior_collision_and_contact(self):
        self.check("@a(0) ∩ @b(0) = ∅; @a(T) ∩ @b(T) = ∅;")
        self.failure("∀ t ∈ [0,T), @a(t) ∩ @b(t) = ∅;")
        self.failure("@a(1.25) ∩ @b(1.25) = ∅;")
        self.failure("∀ t ∈ [0,T), @sky(t) ⊆ @a(t);")
        self.failure("∀ t ∈ [0,1), ‖@a.center(t)-C‖ ≤ 30;", "E_VERIFY_UNKNOWN")

    def test_viewport_scale(self):
        self.check("‖@a.center(0)-[20.4,50]‖ ≤ .5; dist(@a(0),@b(0)) > px(49);")
        self.failure("‖@a.center(0)-[20.4,50]‖ ≤ px(.5);")
        self.failure("‖@a.center(T⁻)-[60.4,50]‖ < px(.5);")
        self.failure("dist(@a(0),@b(0)) > 25;")

    def test_shared_time_and_explicit_overrides(self):
        self.check("""
            @a(0).x = 20;
            @a(T⁻).center = [60,50];
            @a(T).center = @a(0).center;
            ∀ t ∈ [0,T) {
                let A = @a.center;
                ‖A-@a(0).center‖ ≤ 40;
                ‖A-@a(T⁻).center‖ ≤ 40;
                @a ⊆ @sky;
                C ∈ @b;
            }
            ∀ t ∈ [0,T) {
                ∀ i:Fin(2), ‖@a.center-[50+i,50]‖ ≤ 31;
            }
        """)
        self.failure("∀ t ∈ [0,T), @a ∩ @b = ∅;")
        self.failure("∀ t ∈ [0,T), ‖@a.center-@a(0).center‖ ≤ 39;")
        self.failure("∀ t ∈ [0,T), i:Fin(2), ‖@a.center-[50+i,50]‖ ≤ 30;")

    def test_no_implicit_first_frame(self):
        for prefix in ("", "∀ i:Fin(1), ", "∀ u ∈ [0,T), ",
                       "∀ t ∈ [0,T), @a ⊆ @sky; "):
            with self.subTest(prefix=prefix), self.assertRaisesRegex(VelaError, "Specify @id"):
                Compiler(SCENE + "!verify artifact {" + prefix + "@a.x=20;}").check()

    def test_velocity_is_independent_of_position_continuity(self):
        self.check("""
            @a′(0) = @a′(T⁻);
            @a′(0).center = [20,0];
            ∀ t ∈ [0,T), ‖@a′.center‖ ≤ px(40);
        """)
        self.failure("@a(0) ≈ @a(T⁻);")
        self.failure("∀ t ∈ [0,T), ‖@a′.center‖ ≤ px(39);")

    def test_loop_seam_after_optimization(self):
        scene = SCENE.replace('values="20;60"', 'values="20;60;20"')
        self.check("""
            @a(0) ≈ @a(T⁻);
            ‖@a′(0)-@a′(T⁻)‖ ≤ 80;
        """, scene)
        with self.assertRaises(VelaError) as error:
            Compiler(scene + "!verify artifact {‖@a′(0)-@a′(T⁻)‖ ≤ 79;}", optimization=2).check()
        self.assertEqual(error.exception.code, "E_VERIFY")
        self.assertIn("velocity", str(error.exception))

    def test_skew_and_periodic_dashes_in_delivered_scene(self):
        self.check("""
            @svg(0) ≈ @svg(12⁻);
            @silk(0) = @silk(12⁻);
        """, """!vela 0.8;
        svg "0 0 120 60" width=120 height=60 {
          !timeline dur=12s samples=12 repeatCount=indefinite {
            g id=silk transform=$(t=>"skewY("+(12+4*t*(1-t))+")") {
              path "M1 2L80 2" stroke=blue {
                animate stroke-dasharray values="1 9;1 9";
                animate stroke-dashoffset from=0 to=-120;
              }
            }
          }
        }""")

    def test_local_anchor(self):
        self.check("""
            @arm(2⁻)*P = [11,0];
            @arm(2)*[1,0] = [1,0];
            ∀ t ∈ [0,2] {
                let A = @arm*P;
                ‖A-@arm*[1,0]‖ ≤ .01;
                ‖@arm*[0,0]-@arm.point(t)‖ ≤ .01;
            }
            @arm.point(2⁻,1,0) = [11,0];
            @arm.point(2) = [0,0];
            ∀ t ∈ [0,2], ‖@arm.point(t)-svg.point("arm",t)‖ ≤ .01;
        """, """!vela 0.8;
        const P=[1,0];
        svg "0 0 100 100" {
          g id=arm {
            animateTransform transform translate from="0 0" to="10 0" dur=2s repeatCount=indefinite;
            circle 0 0 1;
          }
        }""")

    def test_audio_index(self):
        self.check("wav[0,0] = wav.sample(0,0);", """!vela 0.8;
        svg { !sound 50ms $(s=>.1); }
        !verify {audio.events.length=1; audio.events[0].startFrame=0;}
        """)
