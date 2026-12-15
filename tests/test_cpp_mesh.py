"""Compare geometry before scene packing, including discarded or hidden edges."""

import importlib.util
import unittest
from unittest.mock import patch

from vela import compile_svg
from vela.common.errors import VelaError
from vela.space3d.core.geometry import IDENTITY, apply
from vela.space3d.core.scene import geometry, oval_axes
from vela.vm.runtime import Limits, Runtime

AT = 17
VERTICES = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]]
FACES = [[2., 1., 0.], [0., 3., 2.]]
MATRIX = ((0.3, 1., -0.1), (0.2, -2., 0.4), (0.1, 0.1, 1.), (5., -6., 3.))


def reference(vm, at, kind, values, attrs, matrix):
    vertices, faces, paths = geometry(kind, values, attrs, vm, at)
    vm.charge(at, len(vertices), 112 * len(vertices))
    return [apply(matrix, p, at) for p in vertices], faces, paths


@unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "requires native 3D")
class NativeMeshTests(unittest.TestCase):
    def compare(self, values, attrs, matrix=MATRIX, *, kind="mesh", limits=None, stop=None):
        import _vela_native3d

        def run(collect):
            fields = dict(attrs, clipId="test")
            polls = []

            def cancel():
                polls.append((vm.steps, vm.allocated))
                return len(polls) == stop

            vm = Runtime(limits, cancel)
            try:
                result = collect(vm, AT, kind, values, fields, matrix)
            except VelaError as exc:
                result = exc.code, exc.offset, str(exc), exc.details
            return result, fields, vm.steps, vm.allocated, polls

        expected = run(reference)
        self.assertEqual(run(_vela_native3d.geometry), expected)

    def test_native_collection_does_not_call_python_geometry(self):
        source = """!vela 0.5; svg "0 0 100 100" {
            !space3d {
                mesh $([[0,0,0],[1,0,0],[0,1,0]]) $([[0,1,2]]) fill=teal;
                polyline "-1 0 1, 0 1 0, 1 0 1" stroke=black;
                circle 0 1 2 0.5 fill=red;
            }
        }"""
        expected = compile_svg(source, backend3d="python")
        with (
            patch("vela.space3d.core.scene.geometry", side_effect=AssertionError("Python geometry")),
            patch("vela.space3d.core.scene.oval_axes", side_effect=AssertionError("Python oval")),
            patch("vela.space3d.core.scene.points", side_effect=AssertionError("Python points")),
        ):
            self.assertEqual(compile_svg(source, backend3d="cpp"), expected)

    def test_index_and_edge_order(self):
        for points in (
            VERTICES, [x for row in VERTICES for x in row], "0 0 0, 1 0 0, 1 1 0, 0 1 0",
            [VERTICES[0], ("1", 0., 0.), "1e0 1. 0", [0., 1., "0"]],
        ):
            with self.subTest(points=points):
                values = [points, FACES]
                self.compare(values, {})
                self.compare(values, {"edges": []})
                self.compare(values, {"edges": [[0., "1"], [3., 0.], ["1", 0.], [2., 0.]]})

    def test_invalid_input_and_error_precedence(self):
        for points in ([], [0., 0.], [[1., 0.]], [[False, 0., 0.]], ["1e25", 0., 0.]):
            self.compare([points, FACES], {})
        for rows in ([], [1.], [[1., 2.]], [[2., 2., 3.]], [[2., 2., -1.]],
                     [[0., 1., 0.5]], [[0., 1., "NaN"]]):
            self.compare([VERTICES, rows], {})
        huge = ((1e24, 0., 0.), *IDENTITY[1:3], (1e24, 0., 0.))
        for edges in ("", [[0.]], [[0., 4.]], [[1., 3.]], [[3., 2.]]):
            self.compare([VERTICES, FACES], {"edges": edges}, huge)

    def test_budget_and_cancellation_at_each_stage(self):
        values = [VERTICES, FACES]
        attrs = {"edges": [[0., 2.]]}
        for stop in range(1, 6):
            self.compare(values, attrs, stop=stop)
        for limits in (Limits(steps=6), Limits(allocation=1800), Limits(steps=15)):
            self.compare(values, attrs, limits=limits)

    def test_primitives(self):
        for kind, args in (
            ("polygon", [VERTICES + [VERTICES[-1], VERTICES[0]]]),
            ("polygon", [[VERTICES[0]] * 3]),
            ("polyline", [[x for row in VERTICES for x in row]]),
            ("polyline", [VERTICES[:1]]),
            ("line", VERTICES[0] + VERTICES[2]),
            ("point", VERTICES[0]), ("text", VERTICES[2]),
            ("rect", [1., 2., 3., 4., 5.]), ("plane", [1., 2., 3., "0", 5.]),
        ):
            with self.subTest(kind=kind, args=args):
                self.compare(args, {}, kind=kind)
        for kind, args in (("circle", [0., 1., 2., 3.]), ("ellipse", [0., 1., 2., 3., "4"])):
            for count in ("3", 2., 4.5, 97., 4096., 4097.):
                with self.subTest(kind=kind, count=count):
                    self.compare(args, {"segments": count}, kind=kind)

    def test_analytic_oval(self):
        import _vela_native3d

        for args in ([1., 2., 3., 4.], ["1", 0., 0., 1., 2.], [0., 0., 0., 0.],
                     [0., 0., 0., 1e24]):
            with self.subTest(args=args):
                try:
                    expected = oval_axes(args, MATRIX, AT)
                except VelaError as error:
                    with self.assertRaises(VelaError) as caught:
                        _vela_native3d.oval_axes(Runtime(), AT, args, MATRIX)
                    self.assertEqual(caught.exception.offset, AT)
                    self.assertEqual(caught.exception.code, error.code)
                    self.assertEqual(str(caught.exception), str(error))
                else:
                    self.assertEqual(_vela_native3d.oval_axes(Runtime(), AT, args, MATRIX), expected)

    def test_incomplete_extension_input(self):
        import _vela_native3d

        for kind in ("line", "point", "mesh", "polygon", "circle", "rect"):
            with self.subTest(kind=kind), self.assertRaises(VelaError):
                _vela_native3d.geometry(Runtime(), AT, kind, [], {}, IDENTITY)
        with self.assertRaises(VelaError):
            _vela_native3d.oval_axes(Runtime(), AT, [0., 0., 0.], IDENTITY)
