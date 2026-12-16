"""Compare face winding, light tracks and lazy UV charges before projection."""

import unittest
from types import SimpleNamespace

from vela import Compiler, Limits, VelaError
from vela.space3d.core.geometry import IDENTITY, ZERO, X, Y, Z
from vela.space3d.core.motion import ColorTrack
from vela.space3d.core.panels import triangles
from vela.space3d.core.scene import OVAL_RING, Shape, collect_faces

from .test_native3d import NATIVE

POINTS = [ZERO, X, (1., 1., 0.), Y]
MOTION = (IDENTITY, ((-2., 0., 0.), Y, Z, ZERO), IDENTITY)
LIGHTS = ((Z, .5), (X, .5), (Z, 0.))


@unittest.skipUnless(NATIVE, "requires native 3D")
class FaceTests(unittest.TestCase):
    def compare(self, *, fill="#0103FF", points=POINTS, motion=None, lights=None,
                oval=False, uv=None, limits=None):
        import _vela_native3d

        def run(native):
            vm = Compiler("!vela 0.5; svg {}", limits=limits,
                          backend3d="cpp" if native else "python")
            scene = SimpleNamespace(light=LIGHTS[0], lights=lights, palette={}, colors={},
                                    orbit=SimpleNamespace(samples=2))
            shape = Shape(17, (), "ellipse" if oval else "mesh", {"fill": fill}, points,
                          motion=motion, panel=uv, oval=(ZERO, Y, X) if oval else None)
            faces = [OVAL_RING] if oval else [(0, 1, 2, 3), (0, 1, 2), (0, 2, 1)]
            if uv:
                faces = triangles(vm, faces, tuple(uv), shape.at)
            try:
                if native:
                    result = _vela_native3d.painted_faces(vm, shape.at, scene, shape, faces)
                else:
                    collect_faces(vm, scene, shape, faces, bool(uv))
                    result = shape.faces
            except VelaError as exc:
                result = exc.code, exc.offset, exc.frame, str(exc), exc.details
            else:
                # Equal colors may share a track, but UV clips require distinct identities.
                ids = {}
                result = [(f, (ids.setdefault(c, len(ids)), c.values)
                           if isinstance(c, ColorTrack) else c) for f, c in result]
            return result, vm.steps, vm.allocated, tuple(scene.palette), tuple(scene.colors)

        self.assertEqual(run(False), run(True))

    def test_static_and_animated_shading(self):
        for fill in ("#0103FF", "#Bdf", "none", "transparent", "navy"):
            with self.subTest(fill=fill):
                self.compare(fill=fill)
                self.compare(fill=fill, oval=True)
                self.compare(fill=fill, motion=MOTION, lights=LIGHTS)
        self.compare(motion=(IDENTITY, (ZERO, Y, Z, ZERO), IDENTITY))

    def test_degenerate_faces_precede_bad_paint(self):
        for points in ([ZERO, ZERO, X, Y], [ZERO, X, Z, Y], [ZERO, X, (.2, .2, 0.), Y]):
            self.compare(points=points, fill="transparent")

    def test_uv_tracks_and_lazy_budget(self):
        uv = [p[:2] for p in POINTS]
        self.compare(uv=uv)
        self.compare(uv=uv, lights=LIGHTS)
        bad = [*uv[:3], uv[2]]
        self.compare(uv=bad)
        self.compare(uv=bad, limits=Limits(steps=5))
