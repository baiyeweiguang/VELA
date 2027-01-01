"""Source attribution through shared definitions, clipping and UV tiles."""

import unittest

from vela import Compiler
from vela.preview import inspect_frames

from .test_preview import AVAILABLE
from .test_space import PINHOLE, document, space
from .test_uvmesh import FOLDED


class DrawingIdentityTests(unittest.TestCase):
    def test_fill_and_outline_share_only_their_own_expansion(self):
        for body in (
            "macro card(x){rect3! $x -1 0 1 1 fill=teal stroke=red;} card(-2); card(2);",
            "for(let i=-2;i<=2;i+=4){rect3! $i -1 0 1 1 fill=teal stroke=red;}",
        ):
            with self.subTest(body=body):
                vm = Compiler(space(body))
                vm.compile()
                left, right, left_edge, right_edge = vm.document.nodes[0].children
                self.assertEqual(left.offset, right.offset)
                self.assertNotEqual(left.drawing, right.drawing)
                self.assertEqual(left.drawing, left_edge.drawing)
                self.assertEqual(right.drawing, right_edge.drawing)


@unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
class ProjectionLookupTests(unittest.TestCase):
    def test_plane_locates_the_visible_macro_window(self):
        src = document("""
          macro pane(x) { g! transform=$("translate("+x+" 10)") {
            rect! 0 0 10 10 fill=gold;
          } }
          const x=12;
          stage! mode=ortho fx=10 fy=10 cx=50 cy=50 {
            plane3! -3 -2 0 6 4 viewBox="0 0 60 40"
                transform=$(`translate(${x/10} 0 0)`) texture=$(fragment {
              pane(5);
              pane(30);
            });
          }
        """)
        vm = Compiler(src, optimization=1)
        svg = vm.compile()
        # The second pane is projected to [62,72] in the current pose.
        _, info = inspect_frames(vm, svg, [0], region=(50, 40, 30, 10))
        panes = [node for node in info["nodes"] if "projection" in node]
        self.assertEqual(len(panes), 1)
        pane, = panes
        lines = src.splitlines()
        def line_of(token):
            line, = [i for i, text in enumerate(lines, 1) if token in text]
            return line
        self.assertEqual(pane["line"], line_of("rect! 0 0 10 10 fill=gold"))
        self.assertEqual([(c["name"], c["line"]) for c in pane["calls"]], [
            ("std:3d.scene", line_of("spatial.scene(")),
            ("fragment", line_of("texture=$(fragment")),
            ("pane", line_of("pane(30)")),
        ])
        self.assertEqual(pane["calls"][-1]["args"]["x"], 30)
        self.assertEqual(pane["projection"]["line"], line_of("spatial.plane("))
        self.assertEqual([(c["name"], c["line"]) for c in pane["projection"]["calls"]], [
            ("std:3d.scene", line_of("spatial.scene(")),
            ("plane3", line_of("plane3! -3")),
        ])
        self.assertEqual(pane["affected_pixels"], 100)
        self.assertEqual(pane["overlap_pixels"], 120)

    def test_uv_mesh_probes_each_source_once_across_triangles(self):
        vm = Compiler(space(FOLDED))
        svg = vm.compile()
        _, info = inspect_frames(vm, svg, [0], region=(15, 35, 30, 30))
        painted = [node for node in info["nodes"] if node.get("id") == "paint"]
        self.assertEqual(len(painted), 1)
        self.assertEqual(painted[0]["affected_pixels"], 900)
        self.assertEqual(painted[0]["overlap_pixels"], 900)
        self.assertIn("projection", painted[0])
        # The mesh's two triangles and outline are a single logical source.
        mesh, = [node for node in info["nodes"] if "projection" not in node]
        self.assertGreaterEqual(mesh["fragments"], 2)
        self.assertEqual(mesh["overlap_pixels"], 900)

    def test_clipped_perspective_texture_finds_top_pane_with_one_probe(self):
        src = space("""
          plane3! -3 -2 0 6 4 viewBox="0 0 60 40" transform="rotateY(40)" texture=$(fragment {
            rect! 0 0 60 40 fill=black;
            rect! 20 10 20 20 id=pane fill=gold;
          });
        """, PINHOLE)
        vm = Compiler(src)
        svg = vm.compile()
        self.assertGreater(svg.count(b'href="#__vela_plane_0_content"'), 1)
        _, info = inspect_frames(vm, svg, [0], region=(49, 47, 1, 1), probe=1)
        pane, = info["nodes"]
        self.assertEqual(pane["id"], "pane")
        self.assertEqual(pane["affected_pixels"], 1)
        self.assertIn("fill", pane["fields"])

    def test_unchanged_pixels_are_not_attributed_to_the_top_layer(self):
        src = document("rect! 0 0 50 50 fill=red;rect! 0 0 50 50 fill=red;")
        vm = Compiler(src)
        _, info = inspect_frames(vm, vm.compile(), [0], region=(8, 8, 1, 1))
        self.assertEqual(len(info["nodes"]), 2)
        for node in info["nodes"]:
            self.assertEqual(node["affected_pixels"], 0)
            self.assertNotIn("fields", node)

    def test_ordinary_use_keeps_instance_and_reports_geometry_candidates(self):
        vm = Compiler(document("""
          defs! {
            g! id=sign transform="scale(2)" {
              rect! 0 0 10 10 id=left fill=red;
              rect! 10 0 10 10 id=right fill=blue;
            }
          }
          use! #sign x=10 y=5 id=first;
          use! #sign x=10 y=5 transform="translate(0 40)" id=second;
        """))
        _, info = inspect_frames(vm, vm.compile(), [0], region=(35, 55, 1, 1))
        node, = info["nodes"]
        self.assertEqual(node["id"], "second")
        self.assertEqual(node["affected_pixels"], 1)
        self.assertEqual([child["id"] for child in node["content_candidates"]], ["right"])
