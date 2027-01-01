"""UV coordinates, visibility and vector artwork rendered on triangle meshes."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, format_source

from .test_dynamic3d import frames
from .test_space import PINHOLE, document, space

FOLDED = """
mesh3! $([[-4,2,0],[0,2,0],[3,2,2],[-4,-2,0],[0,-2,0],[3,-2,2]])
    $([[0,3,4,1],[1,4,5,2]]) uv=$([[0,0],[.5,0],[1,0],[0,1],[.5,1],[1,1]])
    viewBox="10 20 200 80" id=roof clipId=outline stroke=navy texture=$(fragment {
    rect! 10 20 100 80 fill=red id=paint;
    rect! 110 20 100 80 fill=blue;
});
"""
CARD = 'mesh3! "-3 3 0 3 3 0 3 -3 0 -3 -3 0" $([[0,1,2],[0,2,3]]) '
UV = "uv=$([[0,0],[1,0],[1,1],[0,1]]) "
ART = " texture=$(fragment { rect! 0 0 1 1 fill=black opacity=.5; });"


class TexturedMesh(unittest.TestCase):
    def compare(self, src, **opts):
        vm = Compiler(src, strict_svg=True, strict_refs=True, **opts)
        out = vm.compile()
        self.assertEqual(vm.byte_count, len(out))
        return ET.fromstring(out)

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

    def test_content_at_current_pose_and_light(self):
        src = document("""
            stage! fx=100 fy=100 light=$([0,0,1]) ambient=$time {
                mesh3! $([[-3,3,0],[3,3,0],[3,-3,0],[-3,-3,0]]) $([[0,1,2,3]])
                    transform=$(`rotateY(${40*time})`) uv="0 0 1 0 1 1 0 1" texture=$(fragment {
                    circle! .5 .5 .4 id=dot opacity=$time;
                });
            }
        """)
        for level in (0, 1, 2):
            times = (0, .125, .6, 1)
            snapshots = frames(src, *times, optimization=level)
            self.assertEqual(len({ET.tostring(v) for v in snapshots}), len(times))

    def test_hidden_mesh_still_defines_its_artwork(self):
        root = self.compare(space(FOLDED + "rect3! -5 -5 3 10 10 fill=blue;"))
        self.assertEqual(len(root.findall(".//*[@id='paint']")), 1)
        self.assertEqual(len(root.find(".//*[@id='outline']")), 0)
        self.assertFalse(root.findall(".//{*}use[@transform]"))

    def test_resolution_clipping_and_budget(self):
        def scene(tolerance):
            return space(
                CARD + UV + f'transform="rotateY(60)" tolerance={tolerance} ' + ART,
                view="eye=$([0,0,4]) near=3 fx=42 fy=42",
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
            UV + "fill=none texture=$(fragment {});",
            UV + "mode=hidden texture=$(fragment {});",
            UV + "mode=wireframe texture=$(fragment {});",
            UV + "tolerance=0 texture=$(fragment {});",
            UV + 'viewBox="0 0 -2 5" texture=$(fragment {});',
            UV + "texture=$(fragment { stage! {} });",
            'uv="0 0 1 0 1 1 0" texture=$(fragment {});',
            'uv="0 0 1 0 1 1 0 -1" texture=$(fragment {});',
            'uv="0 0 1 0 1 1 0 0" texture=$(fragment {});',
            "uv=$([[0,0],[1,0],[1,1]]) texture=$(fragment {});",
            "uv=$([[0,0],[1,0],[1,1],[1,1,0]]) texture=$(fragment {});",
            "uv=$([[0,0],[1,0],[1,1],[NaN,1]]) texture=$(fragment {});",
        ):
            with self.subTest(suffix=suffix), self.assertRaises(VelaError) as cm:
                compile_svg(space(CARD + suffix))
            self.assertEqual(cm.exception.code, "E_3D")


class UVRender(unittest.TestCase):
    def frame(self, src, time=0):
        vm = Compiler(src, strict_refs=True, strict_svg=True, optimization=1)
        program = vm.compile(target="program")
        rgba, _ = program.evaluate("frame", at=time, viewport=(100, 100))

        def pixel(x, y):
            offset = 4 * (y * 100 + x)
            # Composite premultiplied RGBA over white.
            white = 255 - rgba[offset + 3]
            return tuple(channel + white for channel in rgba[offset:offset + 3])

        return pixel

    def test_art_revealed_at_midpoint(self):
        src = space(
            CARD
            + UV
            + """
            texture=$(fragment { rect! 0 0 1 1 fill=red; });
            rect3! -4 -4 1 8 8 fill=blue transform=$(`translate(${5*time} 0 0)`);
            rect3! -4 -4 1 8 8 fill=blue transform=$(`translate(${5*time-10} 0 0)`);
            """,
        )
        pixel = self.frame(src, 1)
        self.assertEqual(pixel(50, 50), (255, 0, 0))
        self.assertEqual(pixel(20, 50), (0, 0, 255))

    def test_occlusion_between_triangles_and_another_object(self):
        pixel = self.frame(
            space("""
            mesh3! $([[-4,4,0], [4,4,0], [4,-4,0], [-4,-4,0],
                    [-2,2,1], [2,2,1], [2,-2,1], [-2,-2,1]])
                $([[4,5,6,7],[0,1,2,3]])
                uv="0 0 .5 0 .5 1 0 1 .5 0 1 0 1 1 .5 1" texture=$(fragment {
                rect! 0 0 .5 1 fill=red;
                rect! .5 0 .5 1 fill=blue;
            });
            rect3! -.5 -4 2 1 8 fill=lime;
        """)
        )
        self.assertEqual(pixel(15, 50), (255, 0, 0))
        self.assertEqual(pixel(35, 50), (0, 0, 255))
        self.assertEqual(pixel(50, 50), (0, 255, 0))

    def test_back_and_translucent_art_across_triangle_joins(self):
        src = space(
            CARD + UV + 'transform=$(`rotateY(${160+20*time})`) ' + ART,
            PINHOLE,
        )
        for t in (0, 1):
            pixel = self.frame(src, t)
            for y in range(35, 65):
                for x in range(35, 65):
                    self.assertTrue(all(abs(channel - 127) <= 1 for channel in pixel(x, y)))
