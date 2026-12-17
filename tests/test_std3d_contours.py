"""Model-space feature edges and the two complementary visibility channels."""

import itertools
import unittest
from dataclasses import asdict
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg

from .test_native3d import NATIVE

SQUARE = (
    'mesh $([[-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]]) '
    '$([[0,1,2],[0,2,3]]) mode=hidden stroke=blue '
)
FOLDED_MESH = (
    'mesh $([[-2,0,0],[2,0,0],[0,1,-1],[0,-1,-1]]) '
    '$([[0,1,2],[1,0,3]]) '
)
FOLD = FOLDED_MESH + 'edges=$([[0,1]]) mode=hidden stroke=blue '
DASHES = 'hiddenStyle=$({stroke:"red","stroke-width":2,"stroke-dasharray":[2,3]})'


def scene(body, view='eye="0 0 10"', **options):
    src = '!vela 0.5;svg "0 0 100 100" { !space3d ' + view + ' mode=ortho fx=10 fy=10 { '
    svg = compile_svg(src + body + " } }", backend3d="cpp", strict_svg=True, **options)
    return ET.fromstring(svg)


@unittest.skipUnless(NATIVE, "requires native 3D contours")
class ContourTests(unittest.TestCase):
    def test_border_and_material_on_flat_mesh(self):
        for square in (SQUARE, SQUARE.replace("[0,2,3]", "[3,2,0]")):
            with self.subTest(square=square):
                self.assertEqual(scene(square + ";")[0].get("d").count("L"), 5)
                boundary = scene(square + "contours=border;")[0].get("d")
                self.assertEqual(boundary.count("L"), 4)
                self.assertEqual(scene(square + "contours=silhouette;")[0].get("d"), boundary)
                self.assertEqual(len(scene(square + "contours=crease creaseAngle=0;")), 0)
                self.assertEqual(len(scene(square + "contours=material groups=$([1,1]);")), 0)
                seam = scene(square + "contours=material groups=$([0,1]);")
                self.assertEqual(seam[0].get("d"), "M60 40L40 60")
                both = scene(square + 'contours="border material" groups=$([0,1]);')
                self.assertEqual(both[0].get("d").count("L"), 5)

    def test_contours_ignore_texture_seams(self):
        # The fold has separate UV coordinates on either side of the shared edge.
        split = (
            'mesh $([[-2,0,0],[2,0,0],[0,1,-1],[2,0,0],[-2,0,0],[0,-1,-1]]) '
            '$([[0,1,2],[3,4,5]]) '
        )
        art = 'uv="0 0 1 0 0 1 0 0 1 0 0 1" { circle .5 .5 .25 fill=teal id=motif; }'
        for mode in ("border", "silhouette", "crease", "material"):
            with self.subTest(mode=mode):
                style = f"groups=$([0,1]) stroke=red contours={mode} "
                plain = scene(FOLDED_MESH + style + ";")
                textured = scene(split + style + art, strict_refs=True)
                self.assertEqual(len(textured.findall(".//*[@id='motif']")), 1)
                self.assertTrue(textured.findall(".//{*}use"))
                self.assertFalse(textured.findall(".//{*}image"))
                expected = [node.get("d") for node in plain if node.get("stroke") == "red"]
                self.assertTrue(expected)
                actual = [node.get("d") for node in textured if node.get("stroke") == "red"]
                self.assertEqual(actual, expected)

    def test_logical_edges_and_crease_threshold(self):
        for fold in (FOLD, FOLD.replace("[1,0,3]", "[3,0,1]")):
            # Only the authored center seam may be selected.
            self.assertEqual(len(scene(fold + "contours=border;")), 0)
            self.assertEqual(len(scene(fold + "contours=crease creaseAngle=91;")), 0)
            self.assertEqual(scene(fold + "contours=crease creaseAngle=90;")[0].get("d"),
                             "M30 50L70 50")
            union = scene(fold + 'contours="crease material" groups=$([0,1]);')
            self.assertEqual(union[0].get("d"), "M30 50L70 50")

    def test_changing_camera_and_nonuniform_pose_reclassify_edges(self):
        for body, view in (
            (FOLD + "contours=silhouette;", 'eye=$(t=>[0,10*t,10-8*t])'),
            (FOLD + 'contours=crease creaseAngle=70 transform=$(t=>"scale(1 1 "+(.25+t)+")");',
             'eye="0 0 10"'),
        ):
            with self.subTest(view=view):
                animation = scene(body, view + ' dur=1s samples=2')[0][0]
                values = animation.get("values").split(";")
                self.assertEqual((values[0], values[-1]), ("M0 0", "M30 50L70 50"))
                times = animation.get("keyTimes").split(";")
                self.assertTrue(any(a == b for a, b in itertools.pairwise(times)))

    def test_hidden_lines_use_one_occlusion_union_and_independent_style(self):
        masks = "rect -.5 -1 1 1 2 fill=gray; rect 0 -1 2 1 2 fill=teal;"
        root = scene(FOLD + DASHES + ";" + masks)
        hidden, visible = root[-2:]
        self.assertEqual(hidden.get("stroke"), "red")
        self.assertEqual(hidden.get("stroke-dasharray"), "2 3")
        self.assertEqual(hidden.get("stroke-width"), "2")
        self.assertEqual(hidden.get("d"), "M45 50L60 50")
        self.assertEqual(visible.get("stroke"), "blue")
        self.assertNotIn("stroke-dasharray", visible.attrib)
        self.assertEqual(visible.get("d"), "M30 50L45 50M60 50L70 50")
        self.assertEqual(len(scene(FOLD + ";" + masks)), len(root) - 1)
        covered = scene(FOLD + DASHES + ";rect -5 -1 1 10 2 fill=gray;")
        self.assertEqual(covered[-1].get("stroke"), "red")
        self.assertEqual(covered[-1].get("d"), "M30 50L70 50")
        clipped = scene(FOLD.replace("-2,0,0", "-8,0,0") + DASHES + ";")
        self.assertEqual(len(clipped), 1)
        self.assertEqual(clipped[0].get("d"), "M0 50L70 50")

    def test_hidden_only_style(self):
        root = scene(FOLD.replace("stroke=blue", "stroke=none") + DASHES
                     + ";rect -.5 -1 1 1 2 fill=gray;")
        self.assertEqual([node.get("stroke") for node in root], ["none", "red"])

    def test_hidden_and_visible_tracks_share_endpoints(self):
        body = FOLD + DASHES + '; rect -.5 -1 1 1 2 transform=$(t=>"translate("+t+" 0 0)");'
        root = scene(body, 'eye="0 0 10" dur=1s samples=2')
        hidden, visible = root[-2][0], root[-1][0]
        self.assertEqual(hidden.get("keyTimes"), visible.get("keyTimes"))
        pairs = zip(hidden.get("values").split(";"), visible.get("values").split(";"), strict=True)
        for dashed, solid in pairs:
            left, right = dashed[1:].split("L")
            self.assertEqual(solid, f"M30 50L{left}M{right}L70 50")

    def test_invalid_options(self):
        for options in ("contours=missing", "creaseAngle=4", "contours=crease creaseAngle=181",
                        "hiddenStyle=$({fill:'red'})", "groups=$([1]) contours=material"):
            with self.subTest(options=options), self.assertRaises(VelaError) as error:
                scene(SQUARE + options + ";")
            self.assertEqual(error.exception.code, "E_3D")

    @staticmethod
    def raw(config=None, samples=2):
        import _vela_native3d as native

        mesh = ["mesh", [(0, 0, 0), (1, 0, 0), (0, 1, 0)], [((0, 1, 2), None)],
                [(0, 1)], None, True, False, False]
        data = {
            "camera": ((0, 0, 4), (0, 0, 0), (0, 1, 0), 0.01, 1e9),
            "lens": (10, 10, 50, 50, False), "viewport": None, "paints": 0,
            "orbit": (0, [0] * samples), "shapes": [mesh if config is None else mesh + [(*config, False)]],
        }
        state = {"steps": 0, "allocated": 0, "limits": asdict(Limits())}
        return native.render_scene(data, {"projection_digits": 6}, state, None)

    def test_static_topology_is_built_once_for_all_frames(self):
        def overhead(samples):
            baseline = self.raw(samples=samples)
            filtered = self.raw((("border",), 30, None, False), samples)
            self.assertEqual(len(filtered["frames"]), samples)
            self.assertEqual(filtered["frames"], baseline["frames"])
            return tuple(filtered["counters"][k] - baseline["counters"][k]
                         for k in ("steps", "allocated"))

        short = overhead(2)
        self.assertTrue(all(n > 0 for n in short))
        self.assertEqual(short, overhead(32))

    def test_binding_rejects_invalid_options_before_rendering(self):
        for config in ((("border",), 30, [], False), (("bad",), 30, None, False),
                       ((), -1, None, False), ((), 30, None, 1)):
            with self.subTest(config=config), self.assertRaises(ValueError):
                self.raw(config)
