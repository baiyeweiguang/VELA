"""Subframe sampling of frozen transforms and camera parameters."""

import unittest
from dataclasses import replace

from vela.space3d.core.geometry import IDENTITY, ZERO, Camera, Lens, X, Y, transform
from vela.space3d.core.posemix import mix
from vela.space3d.core.scene import Scene, Shape
from vela.svg.model import SVG, Element


def matrix(spec):
    return transform(IDENTITY, spec, 0)


def scene_with(*motions):
    scene = Scene(None, None, Element("svg", SVG, [], 0, []), 0)
    scene.shapes = [Shape(0, (), "point", {}, [ZERO], motion=m) for m in motions]
    return scene


class PoseMixTests(unittest.TestCase):
    def assertMatrixNear(self, actual, expected):
        for col, target in zip(actual, expected):
            for a, b in zip(col, target):
                self.assertAlmostEqual(a, b, places=11)

    def test_rotations_choose_short_arc_and_keep_shared_tracks(self):
        for axis in "XYZ":
            for start, stop, mid in [
                (0, 180, 90),
                (0, 270, -45),
                (350, 10, 360),
                (25, 85, 55),
            ]:
                with self.subTest(axis=axis, start=start, stop=stop):
                    parent = "" if stop == 180 else "rotateZ(28) rotateY(42) "
                    spec = parent + "rotate" + axis + "({}) scale(1 3 2)"
                    track = (matrix(spec.format(start)), matrix(spec.format(stop)))
                    scene = scene_with(track, None, track)
                    cam, lens, poses = mix(scene, 0, 0.5)
                    self.assertIs(cam, scene.camera)
                    self.assertIs(lens, scene.lens)
                    self.assertIsNone(poses[1])
                    self.assertIs(poses[0], poses[2])
                    self.assertMatrixNear(poses[0], matrix(spec.format(mid)))

    def test_local_fraction_and_reflected_nonuniform_scale(self):
        track = (
            IDENTITY,
            matrix("translate(2 0 -9) rotateZ(15) scale(1 2 -1)"),
            matrix("translate(6 -8 3) rotateZ(135) scale(9 4 -5)"),
        )
        actual = mix(scene_with(track), 1, 0.25)[2][0]
        self.assertMatrixNear(
            actual, matrix("translate(3 -2 -6) rotateZ(45) scale(3 2.5 -2)")
        )

    def test_preserve_shear_from_parent_scale(self):
        local = "scale(3 1 2) rotateY(21)"
        track = (matrix(local), matrix("rotateX(120) " + local))
        actual = mix(scene_with(track), 0, 0.25)[2][0]
        self.assertMatrixNear(actual, matrix("rotateX(30) " + local))

    def test_camera_lens_and_translation(self):
        scene = scene_with((IDENTITY, matrix("translate(-2 4 8)")))
        a = Camera((0, 0, 10), ZERO, Y, 1, 100, 5)
        b = Camera((4, 4, 10), (2, 0, 0), X, 3, 200, 5)
        scene.cameras = (a, b)
        scene.lenses = (Lens(50, 80, 0, 30, True), Lens(100, 90, 100, 80, True))
        cam, lens, poses = mix(scene, 0, 0.5)
        self.assertEqual(cam.eye, (2, 2, 10))
        self.assertEqual(cam.target, (1, 0, 0))
        self.assertAlmostEqual(cam.up[0], 2**-0.5)
        self.assertEqual((cam.near, cam.far), (2, 150))
        self.assertEqual(lens, Lens(75, 85, 50, 55, True))
        self.assertEqual(poses[0][3], (-1, 2, 4))

    def test_unsafe_intervals(self):
        for other in (matrix("scale(-1 1 1)"), (X, X, Y, ZERO)):
            self.assertIsNone(mix(scene_with((IDENTITY, other)), 0, 0.5))
        scene = scene_with()
        for other in (
            replace(scene.camera, eye=(0, 0, -3)),
            replace(scene.camera, up=(0, -1, 0)),
        ):
            scene.cameras = (scene.camera, other)
            self.assertIsNone(mix(scene, 0, 0.25))
