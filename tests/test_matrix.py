"""Numeric contract for compile-time matrices and the SVG transform parser."""

import math
import unittest
from dataclasses import FrozenInstanceError

from vela.svg.matrix import (
    Matrix,
    MatrixError,
    compose_transforms,
    parse_svg_transform,
    svg_transform_list,
)


class MatrixTests(unittest.TestCase):
    def test_column_order_and_input_snapshot(self):
        values = list(range(1, 17))
        m = Matrix.from_array(values)
        values[0] = -1
        self.assertEqual(m.values, tuple(range(1, 17)))
        self.assertEqual(m * [1, 0, 0, 0], [1, 2, 3, 4])
        self.assertEqual(m.transpose() * [1, 0, 0, 0], [1, 5, 9, 13])
        with self.assertRaises(FrozenInstanceError):
            m.values = ()
        m = Matrix.from_array([1, 2, 3, 4, 5, 6])
        self.assertEqual(m.values, (1, 2, 0, 3, 4, 0, 5, 6, 1))
        self.assertEqual(m.svg(), "matrix(1 2 3 4 5 6)")
        self.assertEqual(parse_svg_transform(m.svg()), m)

    def test_product_order_and_full_transpose(self):
        for move, turn, point, direction, expected in (
            ([1, 0, 0, 1, 10, 20], [0, 1, -1, 0, 0, 0], [1, 2], [1, 2, 0], [8, 21]),
            (
                [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 10, 20, 30, 1],
                [0, 1, 0, 0, -1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1],
                [1, 2, 3],
                [1, 2, 3, 0],
                [8, 21, 33],
            ),
        ):
            a, b = Matrix.from_array(move), Matrix.from_array(turn)
            m = a * b
            self.assertEqual(m * point, expected)
            self.assertEqual(m * point, a * (b * point))
            self.assertNotEqual(m * point, b * a * point)
            self.assertEqual(m * direction, b * direction)
            self.assertEqual(m.inverse() * expected, point)
            self.assertEqual(m.transpose().transpose(), m)
            self.assertEqual(m.transpose(), b.transpose() * a.transpose())
            self.assertEqual(m.transpose().inverse(), m.inverse().transpose())
            self.assertEqual(m.inverse() * m * direction, direction)
            with self.assertRaises(MatrixError):
                m.transpose().svg()

    def test_projective_inverse_and_homogeneous_coordinates(self):
        m = Matrix.from_array([0, 2, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0.5, 3, 4, 5, 1])
        point = [1, 2, 4, 1]
        result = m * point
        self.assertEqual(result, [5, 6, 9, 3])
        self.assertEqual(m * point[:3], [5 / 3, 2, 3])
        for actual, expected in zip(m.inverse() * result, point):
            self.assertAlmostEqual(actual, expected, places=12)
        self.assertEqual(m * [0, 0, -2, 1], [3, 4, 3, 0])
        with self.assertRaisesRegex(MatrixError, "at infinity"):
            _ = m * [0, 0, -2]
        for i, value in enumerate((m * m.inverse()).values):
            self.assertAlmostEqual(value, float(i % 5 == 0), places=12)

    def test_invalid_values_and_singular_matrices(self):
        for data in ([], [0] * 9, [0] * 17, [True] * 6, ["1"] * 6, [math.nan] * 16):
            with self.subTest(data=data), self.assertRaises(MatrixError):
                Matrix.from_array(data)
        for values in ([0] * 6, [1, 2, 2, 4, 5, 6], [7, 21, 29, 87, 0, 0], [0] * 16):
            with self.assertRaisesRegex(MatrixError, "not invertible"):
                Matrix.from_array(values).inverse()
        self.assertEqual(parse_svg_transform("scale(1e-200)").inverse() * [1, 1], [1e200] * 2)
        with self.assertRaisesRegex(MatrixError, "exceeds the finite numeric range"):
            parse_svg_transform("scale(5e-324)").inverse()
        large = parse_svg_transform("scale(1e308)")
        for arg in (
            [],
            [True, 2],
            [1, math.inf],
            [2, 0],
            [0] * 4,
            large,
            Matrix.from_array([0] * 16),
        ):
            with self.subTest(arg=arg), self.assertRaises(MatrixError):
                _ = large * arg


class SVGTransformTests(unittest.TestCase):
    def test_pivot_and_list_order(self):
        text = " translate(1e1, .5), rotate(450 20 30)scale(2 -1) "
        commands = tuple(svg_transform_list(text))
        self.assertEqual(commands[1], ("rotate", (450, 20, 30)))
        m = parse_svg_transform(text)
        self.assertEqual(m, compose_transforms(commands))
        self.assertEqual(m, Matrix.from_array([0, 2, 1, 0, 60, 10.5]))
        self.assertEqual(parse_svg_transform("rotate(-90 3 5)") * [3, 5], [3, 5])
        self.assertEqual(
            parse_svg_transform("matrix(1 2 3 4 5 6)"), Matrix.from_array([1, 2, 3, 4, 5, 6])
        )
        x, y = parse_svg_transform("skewX(45) skewY(20)") * [1, 0]
        self.assertAlmostEqual(x, 1 + math.tan(math.radians(20)))
        self.assertAlmostEqual(y, math.tan(math.radians(20)))

    def test_identity_and_angle_reduction(self):
        for text in ("", " ", "none", "rotate(360)", "rotate(90) rotate(-90)"):
            self.assertEqual(parse_svg_transform(text), Matrix())
        self.assertEqual(parse_svg_transform("rotate(1e20)"), parse_svg_transform("rotate(-80)"))
        self.assertEqual(parse_svg_transform("rotate(390)"), parse_svg_transform("rotate(30)"))

    def test_invalid_syntax_does_not_return_a_partial_transform(self):
        for text in (
            None,
            "scale()",
            "translate(1,)",
            "translate(,1)",
            "scale(2),",
            "rotate(45 1)",
            "skewX(30 2)",
            "scale(2 3 4)",
            "translate(1,,2)",
            "rotate(90) junk",
            "rotate(90),,scale(2)",
            "translate(1e400)",
            "matrix(1 2 3)",
            "foo(1)",
            "inverse()",
            "skewY(NaN)",
            "rotate(2rad)",
            "translate(10px,20px) rotate(90deg)",
            "matrix3d(1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1)",
        ):
            with self.subTest(text=text), self.assertRaises(ValueError):
                parse_svg_transform(text)
