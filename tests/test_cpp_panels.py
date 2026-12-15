"""Compare UV geometry and lazy tile production before SVG formatting."""

import importlib.util
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from vela import VelaError, compile_svg
from vela.space3d.backend import Backend3D
from vela.space3d.core import panels
from vela.space3d.core.geometry import Camera, Lens, View, apply
from vela.vm.runtime import Runtime

from .test_space import PINHOLE, space
from .test_uvmesh import FOLDED


@unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "requires native 3D")
class NativePanels(unittest.TestCase):
    def compare(self, task, stop=None):
        def run(backend):
            charges = []

            def cancel():
                charges.append((vm.steps, vm.allocated))
                return len(charges) == stop

            vm = Runtime(cancel=cancel)
            vm.backend3d = Backend3D(backend, False)
            output = []
            try:
                for item in task(vm):
                    output.append(item)
                    # SVG assembly and lighting consume budget between yields.
                    vm.charge(21, 7, 53)
            except VelaError as exc:
                output.append((exc.code, exc.offset, str(exc)))
            return output, charges

        self.assertEqual(run("cpp"), run("python"))

    def test_uv_formats_and_lazy_fan(self):
        points = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
        for data in (
            points, [x for row in points for x in row], "0 0,1 0,1 1,0 1", points[:-1],
            points[:3] + [[0., -1.]], points[:3] + [[True, 1.]],
            points[:3] + ["1 1"],  # only the second triangle is degenerate
        ):
            def task(vm, data=data):
                uv = panels.uv_points(vm, data, 4, (-5., 2., 31., 24.), 13)
                yield uv
                yield from panels.triangles(vm, [(0, 1, 2, 3)], uv, 13)

            with self.subTest(data=data):
                self.compare(task)
                self.compare(task, stop=3)

    def test_clipping_and_adaptive_subdivision(self):
        cam = Camera((0., 0., 3.), (0., 0., 0.), (0., 1., 0.), 2., 10., 14)
        box = (0., 0., 100., 100.)
        corners = [
            ((-2., 1., 0.), (0., 0.)), ((2., 1., 0.), (1., 0.)),
            ((2., -1., 0.), (1., 1.)), ((-2., -1., 0.), (0., 1.)),
        ]
        rotation = ((.6, 0., .8), (0., 1., 0.), (-.8, 0., .6), (.2, 0., 0.))
        shape = SimpleNamespace(at=13, panel=SimpleNamespace(tolerance=.25))
        for ortho, matrix in ((False, None), (False, rotation), (True, rotation)):
            lens = Lens(72., 75., 50., 50., ortho)

            def task(vm, lens=lens, matrix=matrix):
                if module := vm.backend3d.ensure(13):
                    return module.panel_tiles(vm, 13, cam, lens, box, matrix, corners, .25)
                view = View(cam, lens, box)
                pairs = [(view.local(apply(matrix, p, 13) if matrix else p), uv) for p, uv in corners]
                return panels.tiles(vm, shape, view, pairs)

            with patch("vela.space3d.core.panels.matrix_text", side_effect=lambda coeff: coeff):
                self.compare(task)
                self.compare(task, stop=12)

    def test_cpp_does_not_fall_back_to_python_projection(self):
        source = space(FOLDED, view=PINHOLE)
        expected = compile_svg(source, backend3d="python")
        with (
            patch("vela.space3d.core.panels.tiles", side_effect=AssertionError("Python tiles")),
            patch("vela.space3d.core.panels.View", side_effect=AssertionError("Python projection")),
        ):
            self.assertEqual(compile_svg(source, backend3d="cpp"), expected)
