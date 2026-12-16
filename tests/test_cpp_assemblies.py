"""The same 3D contacts must share cuts, counters and diagnostic locations."""

import importlib.util
import unittest
from unittest.mock import patch

from vela.common.errors import VelaError
from vela.space3d.backend import Backend3D
from vela.space3d.core.assemblies import Island, assemblies, separate_islands
from vela.space3d.core.geometry import IDENTITY
from vela.space3d.core.scene import Scene, Shape
from vela.vm.runtime import Limits, Runtime


def segment(at, x, y, end, *, width="1", **kwargs):
    return Shape(
        at, (), "line", {"stroke-width": width}, [(x, y, 0.), (end, y, 0.)],
        paths=[(0, 1)], **kwargs,
    )


def translation(x):
    return (*IDENTITY[:3], (x, 0., 0.))


@unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "requires native 3D")
class NativeAssemblies(unittest.TestCase):
    def compare(self, shapes, *, pinned=(), limits=None, stop=None):
        scene = Scene(None, None, None, 41)
        scene.orbit = object()
        scene.shapes = shapes

        def run(backend):
            polls = []

            def cancel():
                polls.append((vm.steps, vm.allocated))
                return len(polls) == stop

            vm = Runtime(limits, cancel)
            vm.backend3d = Backend3D(backend, False)
            try:
                linked = assemblies(vm, scene, set(pinned))
                result = separate_islands(vm, scene, linked)
                value = list(linked.items()), [s.faces for s in result.shapes]
            except VelaError as e:
                value = e.code, e.offset, str(e), e.details
            return value, polls, vm.steps, vm.allocated

        expected = run("python")
        with (
            patch("vela.space3d.core.assemblies.Components", side_effect=AssertionError("Python links")),
            patch("vela.svg.matrix.Matrix.inverse", side_effect=AssertionError("Python inverse")),
        ):
            self.assertEqual(run("cpp"), expected)
        return expected[0]

    def test_seams_offset_contacts_and_pinned_shapes(self):
        scope = (object(),)
        shapes = [
            segment(1, -1., 0., 1.),
            segment(2, 0., 0., 2.),
            segment(3, 1., 0.05, -1., width="2px"),
            segment(4, 0., 1., 2., scopes=scope),
            segment(5, 2.01, 1., 3., scopes=scope, width="inherit"),
            segment(6, 3., 1., 5., scopes=(object(),)),
            segment(7, 1., 0., 2.),
        ]
        links, _ = self.compare(shapes, pinned=(6,))
        self.assertEqual(dict(links), {0: 0, 1: 0, 2: 0, 3: 3, 4: 3})
        for n in (1, 5, 8, 10, 14):
            self.compare(shapes, stop=n)
        self.compare(shapes, limits=Limits(allocation=4096))
        self.compare(shapes, limits=Limits(steps=84))

    def test_relative_tracks_and_articulated_parents(self):
        parent = object()
        regular = (translation(5.), translation(8.))
        shifted = (translation(0.), translation(3.))
        singular = ((0., 0., 0.), *IDENTITY[1:])
        shapes = [
            segment(1, 0., 0., 1., motion=regular),
            segment(2, 0., 0., 1., motion=(singular, IDENTITY), motion_group=parent),
            segment(3, 5., 0., 6., motion=shifted),
            segment(4, 0., 0., 1., motion=(singular, IDENTITY)),
            segment(5, 0., 1., 1., motion=regular, motion_group=parent),
        ]
        linked, _ = self.compare(shapes)
        self.assertEqual(linked, [(0, 0), (2, 0), (1, 1), (4, 1)])
        self.compare(shapes, stop=3)

    def test_relative_motion_preserves_small_and_reflected_scales(self):
        # Both tracks translate by one unit. The determinant can underflow
        # even though the inverse is finite. An overflow must keep them apart.
        for scale, together in [(2.**-540, True), (-.25, True), (5e-324, False)]:
            with self.subTest(scale=scale):
                axes = ((1., 0., 0.), (0., scale, 0.), (0., 0., scale))
                track = ((*axes, (0., 0., 0.)), (*axes, (1., 0., 0.)))
                shapes = [
                    segment(1, 0., 0., 1., motion=(IDENTITY, translation(1.))),
                    segment(2, 0., 0., 1., motion=track),
                ]
                links, _ = self.compare(shapes)
                self.assertEqual(bool(links), together)

    def test_painted_scope_and_overlapping_face_boxes(self):
        scope = (object(),)
        mesh = Shape(
            7, (), "mesh", {}, [
                (0., 0., 0.), (1., 0., 0.), (1., 1., 0.),
                (0., 0., 0.), (0., 1., 0.), (-1., 1., 0.),
                (1. + 1e-9, 1., 0.), (2., 1., 0.), (2., 2., 0.),
                (4., 0., 0.), (5., 0., 0.), (4., 1., 0.),
            ], faces=[((i, i+1, i+2), "teal") for i in range(0, 12, 3)], scopes=scope,
        )
        _, faces = self.compare([mesh])
        self.assertEqual([label for _, label in faces[0]],
                         [Island("teal", j) for j in (0, 0, 0, 3)])
        self.compare([mesh], stop=3)
        linked, _ = self.compare([mesh, segment(9, 0., 0.25, 0.5, scopes=scope)])
        self.assertEqual(linked, [(0, 0), (1, 0)])

    def test_malformed_extension_input(self):
        import _vela_native3d

        scene = Scene(None, None, None, 7)
        mesh = Shape(7, (), "mesh", {}, [(0., 0., 0.)], faces=[((0, 1, 2), "red")])
        scene.shapes = [mesh]
        with self.assertRaises(ValueError):
            _vela_native3d.face_islands(Runtime(), mesh)
        with self.assertRaises(ValueError):
            _vela_native3d.assembly_links(Runtime(), scene, set())
        mesh.vertices = [(float("nan"), 0., 0.)] * 3
        with self.assertRaises(ValueError):
            _vela_native3d.face_islands(Runtime(), mesh)
