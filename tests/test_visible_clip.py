"""Visible 3D fill exported to an ordinary SVG clipPath."""

import io
import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg
from vela.preview import inspect_frames

from .test_dynamic3d import BACKENDS, animated
from .test_preview import AVAILABLE
from .test_space import VIEW, document, space

MOVING = document(
    """
    !timeline dur=2s samples=4 fill=freeze {
      !space3d {
        !intrinsic ortho 10 10 50 50;
        rect -4 -4 0 8 8 fill=gold clipId=roof;
        rect -2 -2 1 4 4 fill=red transform=$(t=>"translate("+6*t+" 0 0)");
      }
    }
    rect 0 0 100 100 fill=blue clip-path="url(#roof)";
    """
)


def clip(root, name="roof"):
    return root.find(f".//{{*}}clipPath[@id='{name}']")


class VisibleClip(unittest.TestCase):
    def compile(self, source, **options):
        reference = None
        for vm_kind, renderer in BACKENDS:
            vm = Compiler(
                source,
                strict_refs=True,
                strict_svg=True,
                backend=vm_kind,
                backend3d=renderer,
                **options,
            )
            out = vm.compile()
            self.assertFalse(vm.warnings)
            self.assertEqual(vm.node_count, sum(1 for _ in ET.fromstring(out).iter()))
            self.assertEqual(vm.byte_count, len(out))
            if reference is None:
                reference = out
            else:
                self.assertEqual(out, reference)
        return ET.fromstring(reference)

    def test_forward_reference_hole_and_style_isolation(self):
        src = document(
            'g clip-path="url(#roof)" {circle 50 50 50;} !space3d {'
            + VIEW
            + 'rect -4 -4 0 8 8 fill=gold stroke=red class=house id=base clipId=$("ro"+"of");'
            + "rect -2 -2 1 4 4;}"
        )
        root = self.compile(src)
        d = root.find(".//*[@id='base']/{*}path").get("d")
        self.assertEqual(d.count("M"), 2)
        self.assertEqual(len(clip(root)), 1)
        self.assertEqual(clip(root)[0].attrib, {"d": d})
        self.assertNotIn("clipId", ET.tostring(root, encoding="unicode"))

    def test_hidden_and_offscreen_surfaces_export_empty_clips(self):
        root = self.compile(
            space("""
            rect -1 -1 0 2 2 clipId=covered;
            rect -2 -2 1 4 4;
            polygon "20 20 0 24 20 0 22 22 0" clipId=off;
        """)
        )
        for name in ("covered", "off"):
            self.assertEqual(len(clip(root, name)), 0)

    def test_analytic_ellipse_preserves_rotation(self):
        root = self.compile(space('ellipse 0 0 0 2 1 transform="rotateZ(20)" clipId=roof;'))
        visible = root.find("{*}ellipse")
        copy = clip(root)[0]
        self.assertIn("transform", copy.attrib)
        self.assertEqual(copy.tag, visible.tag)
        self.assertEqual(set(copy.attrib), {"cx", "cy", "rx", "ry", "transform"})
        for k, v in copy.items():
            self.assertEqual(visible.get(k), v)

    def test_shaded_mesh_unions_all_visible_faces_without_lighting(self):
        root = self.compile(
            animated("""
            !light direction=$(t=>[1,0,t+1]);
            mesh $([[-3,-2,0],[0,-2,0],[0,2,0],[3,-2,1]]) $([[0,1,2],[1,3,2]])
              fill=#fff clipId=roof;
        """)
        )
        surfaces = root.findall("{*}path")
        self.assertEqual(len(surfaces), 2)
        self.assertTrue(any(n.find("{*}animate") is not None for n in surfaces))
        self.assertCountEqual([n.get("d") for n in clip(root)], [n.get("d") for n in surfaces])
        self.assertFalse(clip(root).findall(".//{*}animate"))

    def test_dynamic_tracks_use_same_paths_and_cuts(self):
        for level in (0, 1, 2):
            root = self.compile(MOVING, optimization=level, optimize_2d=level != 0)
            body = root.find("{*}path")
            clipped = clip(root)[0]
            self.assertEqual(body.get("d"), clipped.get("d"))
            self.assertEqual(clipped.get("d").count("M"), 2)
            self.assertEqual(clipped[0].attrib, body[0].attrib)

    def test_texture_declarations_and_internal_ids_stay_out_of_clip(self):
        root = self.compile(
            space("""
            plane -4 3 0 4 1 clipId=panel {
              rect 0 0 4 1 id=plate fill=gold;
            }
            mesh $([[-3,-2,0],[0,-2,0],[0,2,0],[3,-2,1]]) $([[0,1,2],[1,3,2]])
              uv=$([[0,1],[.5,1],[.5,0],[1,1]]) clipId=roof {
                rect 0 0 1 1 id=pattern fill=blue;
            }
            """)
        )
        for name, expected in (("roof", 2), ("panel", 1)):
            mask = clip(root, name)
            self.assertEqual(len(mask), expected)
            for node in mask:
                self.assertEqual(set(node.attrib), {"d"})
        for name in ("plate", "pattern"):
            self.assertEqual(len(root.findall(f".//*[@id='{name}']")), 1)

    def test_invalid_targets_ids_and_collisions(self):
        for body in (
            "line 0 0 0 1 0 0 clipId=x;",
            "point 0 0 0 clipId=x;",
            "circle 0 0 0 1 fill=none clipId=x;",
            'mesh "0 0 0 1 0 0 1 1 0" $([[0,1,2]]) mode=hidden clipId=x;',
            'rect 0 0 0 1 1 clipId="";',
            'rect 0 0 0 1 1 clipId="a b";',
            'rect 0 0 0 1 1 clipId="#x";',
        ):
            with self.subTest(body=body), self.assertRaisesRegex(VelaError, "clipId"):
                compile_svg(space(body))
        duplicate = space("rect 0 0 0 1 1 id=x clipId=x;")
        vm = Compiler(duplicate)
        vm.compile()
        self.assertEqual([w.code for w in vm.warnings], ["E_REFERENCE"])
        with self.assertRaisesRegex(VelaError, "Duplicate ID"):
            compile_svg(duplicate, strict_refs=True)

    def test_budget_charges_referenceable_geometry(self):
        src = space("rect 0 0 0 1 1 clipId=x;")
        vm = Compiler(src)
        out = vm.compile()
        for limits in (Limits(nodes=vm.node_count - 1), Limits(output=len(out) - 1)):
            with self.assertRaises(VelaError) as err:
                compile_svg(src, limits=limits)
            self.assertEqual(err.exception.code, "E_BUDGET")

    @unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
    def test_render_tracks_moving_occluder(self):
        from PIL import Image

        vm = Compiler(MOVING, strict_svg=True, strict_refs=True, optimization=2)
        out = vm.compile()
        for t, pixel in [(0, (255, 0, 0)), (1.9, (0, 0, 255))]:
            png, report = inspect_frames(vm, out, [t])
            self.assertFalse(report["browser_messages"])
            im = Image.open(io.BytesIO(png)).convert("RGB")
            self.assertEqual(im.getpixel((50, 50)), pixel)
            self.assertEqual(im.getpixel((25, 25)), (0, 0, 255))
