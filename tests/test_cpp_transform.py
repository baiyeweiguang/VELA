"""Check native affine predicates, transform chains and sampled compositions."""

import unittest
from unittest.mock import patch

from vela import Compiler, VelaError

from .test_dynamic3d import animated
from .test_native3d import NATIVE
from .test_space import space


@unittest.skipUnless(NATIVE, "optional native extension")
class NativeTransformTests(unittest.TestCase):
    def compare(self, source, *, error=False):
        def run(engine):
            vm = Compiler(source, backend="python", backend3d=engine, seed=17)
            if error:
                with self.assertRaises(VelaError) as caught:
                    vm.compile()
                e = caught.exception
                self.assertEqual(e.code, "E_3D")
                result = e.offset, str(e), e.details
            else:
                result = vm.compile()
            return result, vm.steps, vm.allocated

        expected = run("python")
        with (
            patch("vela.space3d.core.motion.compose", side_effect=AssertionError("Python compose")),
            patch("vela.space3d.core.motion.transform", side_effect=AssertionError("Python transform")),
            patch("vela.space3d.core.geometry._affine", side_effect=AssertionError("Python affine")),
        ):
            self.assertEqual(run("cpp"), expected)

    def test_nested_and_sampled_composition(self):
        self.compare(animated("""
            g transform="" {
              g transform="translate(1,2,0) rotateX(-20) rotateZ(1e22) scale(1 -1 2)" {
                g transform=$(t=>"rotateY("+t*71+") translate(0 0 1)") {
                  point 1 2 3 transform=$(t=>matrix([1,0,0,0, 0,1,t,0, 0,0,1,0, t,0,0,1]));
                  point 0 0 0 transform="matrix3d(1 0 0 0 0 1 0 0 0 0 1 0 1 0 1 1) scale(.5)";
                }
              }
            }
        """))

    def test_exact_determinant(self):
        for cols in (
            # Determinant is one, even though the rounded products coincide.
            "134217728,134217727,0,0,134217729,134217728,0,0,0,0,1,0",
            "5e-324,0,0,0,0,5e-324,0,0,0,0,5e-324,0",
            "0,5e-324,0,0,0,0,1e24,0,-1e-300,0,0,0",
        ):
            with self.subTest(cols=cols):
                self.compare(space(f"point 0 0 0 transform=$([{cols},1,0,0,1]);"))

    def test_coordinate_overflow_in_model_static_and_animated_geometry(self):
        model = ('!vela 0.5; import {box,transform} from "std:3d";'
                 'const m=transform(box(4),[1e24,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1]);svg;')
        for source, at, frame in (
            (model, "(", None),
            (space('point 2 0 0 transform="scale(1e24)";'), "point", None),
            (animated('point 2 0 0 transform=$(t=>t?"scale(1e24)":"scale(1)");'), "point", 1),
        ):
            with self.subTest(source=source), self.assertRaises(VelaError) as caught:
                Compiler(source, backend3d="cpp").compile()
            e = caught.exception
            self.assertEqual((e.code, e.offset, e.frame), ("E_3D", source.index(at), frame))
            self.assertEqual(str(e), "Transformed coordinates exceed the 3D coordinate range")

    def test_diagnostic_precedence_and_keyframe(self):
        for text in (
            "scale(0) invalid()",
            "translate(1e24 0 0) translate(1e24 0 0) scale(0)",
            "scale(1e24) scale(2)",
            "matrix3d(1 2 3)",
            "matrix3d(.1 .2 .3 0 .3 .45 .1 0 .1 .2 .3 0 0 0 0 1) invalid()",
        ):
            with self.subTest(text=text):
                self.compare(animated(
                    'point 0 0 0 transform=$((t,i)=>i===1?"' + text + '":"rotateX(0)");'
                ), error=True)
        self.compare(
            space('g transform="scale(1e24)" {point 0 0 0 transform="scale(2)";}'),
            error=True,
        )
