"""Check native affine predicates, transform chains and time-dependent compositions."""

import unittest

from vela import Compiler, VelaError

from .test_space import space


class TransformTests(unittest.TestCase):
    def compare(self, source):
        outcomes = []
        for numeric in (True, False):
            program = Compiler(source, numeric=numeric, seed=17).compile(target="program")
            snapshots = [program.evaluate("svg", at=t)[0] for t in (0, .5, 1, .5)]
            self.assertEqual(snapshots[1], snapshots[-1])
            self.assertIn(b"<circle", snapshots[0])
            outcomes.append(snapshots)
        self.assertEqual(*outcomes)
        return outcomes[0]

    def test_nested_composition(self):
        poses = self.compare(space("""
            group3! transform="" {
              group3! transform="translate(1,2,0) rotateX(-20) rotateZ(1e22) scale(1 -1 2)" {
                group3! transform=$("rotateY("+time*71+") translate(0 0 1)") {
                  point3! 1 2 3 transform=$(matrix([1,0,0,0, 0,1,time,0, 0,0,1,0, time,0,0,1]));
                  point3! 0 0 0 transform="matrix3d(1 0 0 0 0 1 0 0 0 0 1 0 1 0 1 1) scale(.5)";
                }
              }
            }
        """))

        self.assertNotEqual(poses[0], poses[1])

    def test_exact_determinant(self):
        for cols in (
            # Determinant is one, even though the rounded products coincide.
            "134217728,134217727,0,0,134217729,134217728,0,0,0,0,1,0",
            "5e-324,0,0,0,0,5e-324,0,0,0,0,5e-324,0",
            "0,5e-324,0,0,0,0,1e24,0,-1e-300,0,0,0",
        ):
            with self.subTest(cols=cols):
                self.compare(space(f"point3! 0 0 0 transform=$([{cols},1,0,0,1]);"))

    def test_coordinate_overflow_in_static_and_animated_geometry(self):
        for source, at in (
            (space('mesh3! "2 0 0 0 1 0 0 0 1" $([[0,1,2]]) transform="scale(1e24)";'), "mesh3!"),
            (space('point3! 2 0 0 transform="scale(1e24)";'), "point3!"),
        ):
            with self.subTest(source=source), self.assertRaises(VelaError) as caught:
                Compiler(source).compile()
            e = caught.exception
            self.assertEqual((e.code, e.offset), ("E_3D", source.index(at)))
            self.assertEqual(str(e), "Transformed coordinates exceed the 3D coordinate range")
        src = space('point3! 2 0 0 transform=$(time?"scale(1e24)":"scale(1)");')
        program = Compiler(src).compile(target="program")
        first = program.evaluate("svg", at=0)[0]
        with self.assertRaisesRegex(ValueError, f"E_3D at byte {src.index('point3!')}: Transformed coordinates"):
            program.evaluate("svg", at=1)
        self.assertEqual(program.evaluate("svg", at=0)[0], first)

    def test_diagnostic_precedence_at_evaluation_time(self):
        for text in (
            "scale(0) invalid()",
            "translate(1e24 0 0) translate(1e24 0 0) scale(0)",
            "scale(1e24) scale(2)",
            "matrix3d(1 2 3)",
            "matrix3d(.1 .2 .3 0 .3 .45 .1 0 .1 .2 .3 0 0 0 0 1) invalid()",
        ):
            with self.subTest(text=text):
                source = space(
                    'point3! 0 0 0 transform=$(time===1?"' + text + '":"rotateX(0)");'
                )
                program = Compiler(source).compile(target="program")
                self.assertIn(b"<circle", program.evaluate("svg", at=0)[0])
                with self.assertRaisesRegex(ValueError, "E_3D"):
                    program.evaluate("svg", at=1)
        with self.assertRaises(VelaError) as caught:
            Compiler(space('group3! transform="scale(1e24)" {point3! 0 0 0 transform="scale(2)";}')).compile()
        self.assertEqual(caught.exception.code, "E_3D")
