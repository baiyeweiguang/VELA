"""Mesh validation and collection through the public VELA compiler API."""

import json
import unittest
from xml.etree import ElementTree as ET

from .spatial import LIB, render_source
from vela import Compiler, Limits, VelaError, compile_svg


VERTICES = [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]]
FACES = [[2, 1, 0], [0, 3, 2]]


def mesh(vertices=VERTICES, faces=FACES, edges=None):
    fields = f"mesh3! $({json.dumps(vertices)}) $({json.dumps(faces)})"
    return fields if edges is None else fields + f" edges=$({json.dumps(edges)})"


def program(shape):
    return render_source(shape + " stroke=navy;", "mode=ortho fx=10 fy=10")


def drawing(shape):
    return ET.fromstring(compile_svg(program(shape)))


class MeshTests(unittest.TestCase):
    def test_scene_contains_ordinary_and_analytic_geometry(self):
        source = """vela! 0.5;""" + LIB + """svg! "0 0 100 100" {
            stage! {
                mesh3! $([[0,0,0],[1,0,0],[0,1,0]]) $([[0,1,2]]) fill=teal;
                polyline3! "-1 0 1, 0 1 0, 1 0 1" stroke=black;
                circle3! 0 1 2 0.5 fill=red;
            }
        }"""
        nodes = ET.fromstring(compile_svg(source))
        self.assertTrue(any(n.get("fill") == "teal" for n in nodes))
        self.assertTrue(any(n.get("stroke") == "black" for n in nodes))
        self.assertTrue(any(n.get("fill") == "red" for n in nodes))

    def test_index_and_edge_order(self):
        for points in (
            VERTICES, [x for row in VERTICES for x in row], "0 0 0, 1 0 0, 1 1 0, 0 1 0",
            [VERTICES[0], ("1", 0, 0), "1e0 1. 0", [0, 1, "0"]],
        ):
            with self.subTest(points=points):
                fill, lines = drawing(mesh(points))
                self.assertEqual(lines.get("d"), "M60 40L60 50M60 50L50 50M50 50L60 40M50 50L50 40M50 40L60 40")
                hidden, = drawing(mesh(points, edges=[]))
                self.assertEqual(hidden.attrib, fill.attrib)
                _, visible = drawing(mesh(points, edges=[[0, "1"], [3, 0], ["1", 0], [2, 0]]))
                self.assertEqual(visible.get("d"), "M50 50L60 50M50 40L50 50M60 40L50 50")

    def invalid(self, shape):
        with self.subTest(shape=shape), self.assertRaises(VelaError) as error:
            drawing(shape)
        self.assertEqual(error.exception.code, "E_3D")

    def test_invalid_input_and_error_precedence(self):
        for points in ([], [0, 0], [[1, 0]], [[False, 0, 0]], ["1e25", 0, 0]):
            self.invalid(mesh(points))
        for rows in ([], [1], [[1, 2]], [[2, 2, 3]], [[2, 2, -1]], [[0, 1, .5]], [[0, 1, "NaN"]]):
            self.invalid(mesh(faces=rows))
        for edges in ("", [[0]], [[0, 4]], [[1, 3]]):
            self.invalid(mesh(edges=edges))
        self.invalid(mesh(edges=[[3, 2]]) + ' transform="translate(1e24 0 0) scale(1e24 1 1)"')

    def test_budget_and_cancellation(self):
        source = program(mesh(edges=[[0, 2]]))
        vm = Compiler(source)
        vm.compile()
        for metric, used in (("steps", vm.steps), ("allocation", vm.allocated)):
            with self.subTest(metric=metric), self.assertRaises(VelaError) as caught:
                compile_svg(source, limits=Limits(**{metric: used - 1}))
            self.assertEqual(caught.exception.details["budget"]["metric"], metric)
        for stop in range(1, 6):
            polls = 0

            def cancel():
                nonlocal polls
                polls += 1
                return polls >= stop

            with self.assertRaises(VelaError) as caught:
                compile_svg(source, cancel=cancel)
            self.assertEqual(caught.exception.code, "E_BUDGET")
            self.assertEqual(polls, stop)

    def test_primitives(self):
        closed = VERTICES + [VERTICES[-1], VERTICES[0]]
        self.assertEqual(drawing(f"polygon3! $({closed})")[-1].get("d"), "M50 50L60 50L60 40L50 40L50 50")
        self.invalid("polygon3! $([[0,0,0],[0,0,0],[0,0,0]])")
        self.invalid("polyline3! $([[0,0,0]])")
        self.invalid("plane3! 1 2 3 0 5")
        for shape in ("polyline3! $([0,0,0,1,0,0,1,1,0,0,1,0])", "line3! 0 0 0 1 1 0",
                      "point3! 0 0 0", "text3! 1 1 0", "rect3! 1 2 3 4 5"):
            self.assertTrue(len(drawing(shape)))
        for kind in ("circle3! 0 1 2 3", "ellipse3! 0 1 2 3 4"):
            for count in (2, 4.5, 4097):
                self.invalid(f"{kind} segments={count}")
            for count in (3, 97, 4096):
                # Restrict the budget for large tessellations at the public boundary.
                if count == 4096:
                    with self.assertRaises(VelaError) as caught:
                        compile_svg(program(f"{kind} segments={count}"), limits=Limits(steps=4095))
                    self.assertEqual(caught.exception.code, "E_BUDGET")
                else:
                    self.assertEqual(drawing(f"{kind} segments={count}")[-1].get("d").count("L"), count)

    def test_analytic_oval(self):
        circle = drawing("circle3! 1 2 3 2")[-1]
        self.assertEqual([circle.get(k) for k in ("cx", "cy", "r")], ["60", "30", "20"])
        ellipse = drawing("ellipse3! 1 0 0 1 2")[-1]
        self.assertEqual([ellipse.get(k) for k in ("cx", "cy", "rx", "ry")], ["60", "50", "10", "20"])
        self.invalid("circle3! 0 0 0 0")
        self.invalid('circle3! 0 0 0 1e24 transform="scale(2)"')

    def test_incomplete_input(self):
        for kind in ("line3!", "point3!", "mesh3!", "polygon3!", "circle3!", "rect3!", "ellipse3! 0 0 0"):
            self.invalid(kind)
