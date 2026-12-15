"""Check native subframe poses before projection and SVG rounding."""

import unittest
from dataclasses import replace
from unittest.mock import patch

from vela import Compiler
from vela.space3d.backend import Backend3D
from vela.space3d.core.geometry import IDENTITY, ZERO, X, Y
from vela.space3d.core.posemix import mix

from .test_dynamic3d import animated
from .test_native3d import NATIVE
from .test_posemix import matrix, scene_with
from .test_refinement import CLOCK, CROSSING


@unittest.skipUnless(NATIVE, "native 3D extension required")
class NativePoseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.native = Backend3D("cpp", False).ensure(0)

    def compare(self, scene, i=0, t=.5, degrees=0.):
        reference = mix(scene, i, t)
        if reference and degrees:
            camera, lens, matrices = reference
            reference = camera.orbit(degrees), lens, matrices
        actual = self.native.mix(scene, i, t, degrees)
        self.assertEqual(actual, reference)
        return actual

    def test_half_turn_short_arc_and_shared_shear(self):
        for axis in "XYZ":
            for degrees in (180, 270, 359.99):
                with self.subTest(axis=axis, degrees=degrees):
                    shear = "scale(2 4 -1) rotateY(15)"
                    track = (IDENTITY, matrix(shear), matrix(f"rotate{axis}({degrees}) " + shear))
                    scene = scene_with(track, None, track)
                    cam, lens, poses = self.compare(scene, i=1, t=.375)
                    self.assertIs(cam, scene.camera)
                    self.assertIs(lens, scene.lens)
                    self.assertIs(poses[0], poses[2])
                    self.assertIsNone(poses[1])

    def test_camera_and_lens_then_orbit_with_source(self):
        scene = scene_with((IDENTITY, matrix("translate(1 2 -4)")))
        a = replace(scene.camera, at=142, calls=(("macro", 76),))
        b = replace(a, eye=(1., 5., 8.), target=(1., 2., 0.), up=X, near=1., far=50.)
        scene.cameras = (a, b)
        scene.lenses = (scene.lens, replace(scene.lens, fx=85., cy=12.))
        for angle in (-2.1e21, -110., 0., 360., 734.12):
            with self.subTest(angle=angle):
                self.assertEqual(self.native.orbit_camera(a, angle), a.orbit(angle))
                camera = self.compare(scene, t=.1875, degrees=angle)[0]
                self.assertIs(camera.calls, a.calls)

    def test_unsafe_cuts(self):
        for other in (matrix("scale(-1 1 1)"), (X, X, Y, ZERO)):
            self.assertIsNone(self.compare(scene_with((IDENTITY, other))))
        scene = scene_with()
        camera = scene.camera
        for b in (replace(camera, eye=(0., 0., -1.)), replace(camera, up=(0., -1., 0.))):
            scene.cameras = (camera, b)
            self.assertIsNone(self.compare(scene))
        scene.cameras = None
        scene.lenses = (scene.lens, replace(scene.lens, ortho=True))
        self.assertIsNone(self.compare(scene))

    def test_native_refinement_does_not_run_python_pose_math(self):
        source = animated(CROSSING, CLOCK)
        ref = Compiler(source, seed=71, backend3d="python")
        vm = Compiler(source, seed=71, backend3d="cpp")
        expected = ref.compile()
        with patch("vela.space3d.core.refinement.mix", side_effect=AssertionError("Python pose mix")):
            self.assertEqual(vm.compile(), expected)
        self.assertGreater(vm.backend3d.counters["refinement_frames"], 0)
        self.assertEqual((vm.steps, vm.allocated), (ref.steps, ref.allocated))
