"""UV coordinates, visibility and vector artwork rendered on triangle meshes."""

import io
import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, format_source
from vela.preview import inspect_frames

from .test_dynamic3d import BACKENDS, animated, tracks
from .test_preview import AVAILABLE
from .test_space import PINHOLE, document, space

FOLDED = """
mesh $([[-4,2,0],[0,2,0],[3,2,2],[-4,-2,0],[0,-2,0],[3,-2,2]])
    $([[0,3,4,1],[1,4,5,2]]) uv=$([[0,0],[.5,0],[1,0],[0,1],[.5,1],[1,1]])
    viewBox="10 20 200 80" id=roof clipId=outline stroke=navy {
    rect 10 20 100 80 fill=red id=paint;
    rect 110 20 100 80 fill=blue;
}
"""
CARD = 'mesh "-3 3 0 3 3 0 3 -3 0 -3 -3 0" $([[0,1,2],[0,2,3]]) '
UV = "uv=$([[0,0],[1,0],[1,1],[0,1]]) "
ART = "{ rect 0 0 1 1 fill=black opacity=.5; }"


class TexturedMesh(unittest.TestCase):
    def compare(self, src, **opts):
        results = []
        for backend, renderer in BACKENDS:
            vm = Compiler(
                src,
                backend=backend,
                backend3d=renderer,
                strict_svg=True,
                strict_refs=True,
                **opts,
            )
            out = vm.compile()
            self.assertEqual(vm.byte_count, len(out))
            results.append((out, vm.steps, vm.allocated))
        for result in results[1:]:
            self.assertEqual(result, results[0])
        return ET.fromstring(results[0][0])

    def test_fan_preserves_uv_placement_edges_and_clip(self):
        src = space(FOLDED)
        root = self.compare(src)
        self.assertEqual(compile_svg(src), compile_svg(format_source(src, True)))
        self.assertEqual(len(root.findall(".//*[@id='paint']")), 1)
        self.assertEqual(len(root.findall(".//*[@id='roof']")), 1)
        self.assertEqual(len(root.findall(".//*[@id='outline']/{*}path")), 4)
        self.assertCountEqual(
            [u.get("transform") for u in root.findall(".//{*}use[@transform]")],
            ["matrix(0.4 0 0 0.5 6 20)"] * 2 + ["matrix(0.3 0 0 0.5 17 20)"] * 2,
        )
        # No diagonal stroke introduced by the fan. The two quads share one edge.
        d = root.find(".//{*}path[@stroke='navy']").get("d")
        self.assertEqual(d, "M10 30L10 70M10 70L80 70M50 70L50 30M10 30L80 30M80 70L80 30")
        self.assertFalse(root.findall(".//{*}image"))
        self.assertFalse(root.findall(".//{*}script"))

    def test_uv_formats_and_mirror(self):
        def svg(uv):
            return compile_svg(space(CARD + "uv=" + uv + ART))

        expected = svg("$([[0,0],[1,0],[1,1],[0,1]])")
        self.assertEqual(expected, svg("$([0,0,1,0,1,1,0,1])"))
        self.assertEqual(expected, svg('"0,0 1,0 1,1 0,1"'))
        self.assertIn(b"matrix(-60 0 0 60 80 20)", svg('"1 0 0 0 0 1 1 1"'))

    def test_content_once_animated_poses_and_light(self):
        src = document("""
        let calls=0;
        !timeline dur=4s keyTimes=$([0,.125,.6,1]) {
            !space3d {
                !intrinsic 100 100;
                !light direction=$(t=>[0,0,1]) ambient=$(t=>t);
                mesh $([[-3,3,0],[3,3,0],[3,-3,0],[-3,-3,0]]) $([[0,1,2,3]])
                    transform=$(t=>"rotateY("+40*t+")") uv="0 0 1 0 1 1 0 1" {
                    calls++;
                    circle .5 .5 .4 id=dot { animate opacity values=$(t=>t); }
                }
            }
        }
        text { !text $calls; }
        """)
        for level in (0, 1, 2):
            root = self.compare(src, optimization=level)
            self.assertEqual(root[-1].text, "1")
            self.assertEqual(len(root.findall(".//*[@id='dot']")), 1)
            self.assertTrue(tracks(root, "fill"))
            self.assertTrue(tracks(root, "display"))
            self.assertIn(
                0.125,
                [float(t) for a in tracks(root, "display") for t in a.get("keyTimes").split(";")],
            )
            self.assertEqual(tracks(root, "opacity")[0].get("values"), "0;0.125;0.6;1")

    def test_hidden_mesh_still_defines_its_artwork(self):
        root = self.compare(space(FOLDED + "rect -5 -5 3 10 10 fill=blue;"))
        self.assertEqual(len(root.findall(".//*[@id='paint']")), 1)
        self.assertEqual(len(root.find(".//*[@id='outline']")), 0)
        self.assertFalse(root.findall(".//{*}use[@transform]"))

    def test_resolution_clipping_and_budget(self):
        def scene(tolerance):
            return space(
                CARD + UV + f'transform="rotateY(60)" tolerance={tolerance} ' + ART,
                view="!camera 0 0 4 near=3;!intrinsic 42 42;",
            )

        fine = len(self.compare(scene(0.15)).findall(".//{*}use[@transform]"))
        coarse = len(self.compare(scene(1.5)).findall(".//{*}use[@transform]"))
        self.assertGreater(fine, coarse)
        for limits in (Limits(nodes=30), Limits(output=700), Limits(steps=1000)):
            with self.assertRaises(VelaError) as cm:
                compile_svg(scene(0.001), limits=limits)
            self.assertEqual(cm.exception.code, "E_BUDGET")

    def test_invalid_mesh(self):
        for suffix in (
            ART,
            UV + ";",
            UV + "fill=none {}",
            UV + "mode=hidden {}",
            UV + "mode=wireframe {}",
            UV + "tolerance=0 {}",
            UV + 'viewBox="0 0 -2 5" {}',
            UV + "{ !space3d {} }",
            'uv="0 0 1 0 1 1 0" {}',
            'uv="0 0 1 0 1 1 0 -1" {}',
            'uv="0 0 1 0 1 1 0 0" {}',
            "uv=$([[0,0],[1,0],[1,1]]) {}",
            "uv=$([[0,0],[1,0],[1,1],[1,1,0]]) {}",
            "uv=$([[0,0],[1,0],[1,1],[NaN,1]]) {}",
        ):
            with self.subTest(suffix=suffix), self.assertRaises(VelaError) as cm:
                compile_svg(space(CARD + suffix))
            self.assertEqual(cm.exception.code, "E_3D")


@unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
class UVRender(unittest.TestCase):
    def frame(self, src, time=0):
        from PIL import Image

        vm = Compiler(src, strict_refs=True, strict_svg=True, optimization=1)
        data, report = inspect_frames(vm, vm.compile(), [time])
        self.assertFalse(report["browser_messages"])
        return Image.open(io.BytesIO(data)).convert("RGB")

    def test_art_revealed_only_during_refinement(self):
        src = animated(
            CARD
            + UV
            + """
            { rect 0 0 1 1 fill=red; }
            rect -4 -4 1 8 8 fill=blue transform=$(t=>"translate("+10*t+" 0 0)");
            rect -4 -4 1 8 8 fill=blue transform=$(t=>"translate("+(10*t-10)+" 0 0)");
            """,
            "dur=2s samples=1",
        )
        im = self.frame(src, 1)
        self.assertEqual(im.getpixel((50, 50)), (255, 0, 0))
        self.assertEqual(im.getpixel((20, 50)), (0, 0, 255))

    def test_occlusion_between_triangles_and_another_object(self):
        im = self.frame(
            space("""
            mesh $([[-4,4,0], [4,4,0], [4,-4,0], [-4,-4,0],
                    [-2,2,1], [2,2,1], [2,-2,1], [-2,-2,1]])
                $([[4,5,6,7],[0,1,2,3]])
                uv="0 0 .5 0 .5 1 0 1 .5 0 1 0 1 1 .5 1" {
                rect 0 0 .5 1 fill=red;
                rect .5 0 .5 1 fill=blue;
            }
            rect -.5 -4 2 1 8 fill=lime;
        """)
        )
        self.assertEqual(im.getpixel((15, 50)), (255, 0, 0))
        self.assertEqual(im.getpixel((35, 50)), (0, 0, 255))
        self.assertEqual(im.getpixel((50, 50)), (0, 255, 0))

    def test_back_and_translucent_art_across_triangle_joins(self):
        src = animated(
            CARD + UV + 'transform=$(t=>"rotateY("+(160+40*t)+")") ' + ART,
            lens=PINHOLE,
        )
        for t in (0, 1):
            region = self.frame(src, t).convert("L").crop((35, 35, 65, 65))
            lo, hi = region.getextrema()
            self.assertLessEqual(max(abs(lo - 127), abs(hi - 127)), 1)
