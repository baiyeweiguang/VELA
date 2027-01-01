"""End-to-end checks for opt-in sharing of static SVG subtrees."""

import gzip
import io
import json
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, parse, serialize
from vela.__main__ import main
from vela.preview import SourceMap, inspect_frames
from vela.svg.model import SVG

from .test_preview import AVAILABLE
from .test_space import document

PORTABLE = {"optimization": 1, "optimize_2d": True}
CHROMIUM = {"optimization": 2, "optimize_2d": True, "svg_target": "chromium"}

CURVE = "M1 2C9.3 15.1 24.9 12.33 42.3 4.7S78.1 17.4 95.1 3.8"
PAINT = "stroke=#db8041 stroke-linecap=round stroke-width=1.5 fill=none"
TILES = """vela! 0.3;
macro paint(x,y) {
    g! transform=$("translate("+x+" "+y+")") {
        circle! 0 0 4 fill=#183e45;
        g! { rect! -3 -3 5 5 fill=#d39138; circle! 0 0 1 fill=#b93924; }
    }
}
svg! "0 0 100 100" {
    defs! { circle! 0 0 1 id=ra; }
    for(let i=0;i<80;i++){paint(5+i%10*10,5+Math.floor(i/10)*10);}
}"""
PATHS = f"""for(let i=0;i<100;i++){{
  path! "{CURVE}" transform=$("translate(0 "+i+")") fill=none
           stroke=$(i%2?"red":"blue") stroke-width=$(i/30+0.1) opacity=$(i/100);
}}"""
LAYERS = """for(let i=0;i<60;i++){
  const d="M1 "+i+"C12 6 15 "+(i+1)+" 32 "+i+"S51 20 82 7";
  g! fill=none stroke-linecap=round {
      path! $(d) stroke=#9a2031 stroke-width=$(5+i/100);
      path! $(d) stroke=#12d7ae stroke-width=3 opacity=.8;
      path! $(d) stroke=#b8d123 stroke-width=1 opacity=$(i/100);
  }
}"""
STYLES = "for(let i=0;i<140;i++){circle! $(i) 5 6 " + PAINT + " opacity=$(i/140);}"
CONTEXT = """vela! 0.3;
svg! "0 0 100 100" {
  g! display=none {
    g! id=field fill=blue {
      for(let i=0;i<80;i++){
        g! transform=$(`translate(${5+i%10*10} ${5+Math.floor(i/10)*10})`) {
          circle! 0 0 4 fill=context-fill;
          circle! 0 0 1 fill=white;
        }
      }
    }
  }
  use! #field fill=red;
}"""
CONTEXT_STROKE = TILES.replace("#183e45", "context-stroke").replace(
    'svg! "0 0 100 100"', 'svg! "0 0 100 100" stroke=blue'
)
CONTEXT_LAYERS = document(LAYERS.replace("stroke=#9a2031", "stroke=context-fill"))


def packed(svg):
    return len(gzip.compress(svg, compresslevel=9, mtime=0))


class ReuseTests(unittest.TestCase):
    def optimized(self, src, options=PORTABLE):
        original = compile_svg(src)
        vm = Compiler(src, strict_refs=True, strict_svg=True, **options)
        out = vm.compile()
        self.assertEqual(vm.byte_count, len(out))
        self.assertEqual(serialize(parse(src, **options)), out)
        self.assertFalse(vm.references.pending or vm.references.duplicates)
        self.assertLess(len(out), len(original))
        # System zlib and zlib-rs can choose different DEFLATE matches.
        # Check both compressors independently. Rust tests verify the exact
        # counter against a second compression of each serialized document.
        self.assertLess(packed(out), packed(original))
        stats = vm.manifest(out)["svg_optimization"]
        self.assertEqual(stats["reuse_bytes_saved"], len(original) - len(out))
        self.assertGreater(stats["reuse_gzip_bytes_saved"], 0)
        return vm, ET.fromstring(out), stats

    def test_nested_group_id_collision_and_source_map(self):
        vm, root, stats = self.optimized(TILES)
        self.assertEqual((stats["group_defs"], stats["group_uses"]), (1, 80))
        self.assertEqual(vm.references.ids, {"ra", "rb"})
        self.assertEqual(root[0][0].get("id"), "ra")
        self.assertEqual(root[-1][0].get("id"), "rb")
        self.assertEqual(root[-1][0][1].tag, f"{{{SVG}}}g")
        self.assertIsNone(root[-1][0].get("transform"))
        for i, use in enumerate(root[1:-1]):
            self.assertEqual(use.get("href"), "#rb")
            self.assertEqual(
                use.get("transform"), f"translate({5 + i % 10 * 10} {5 + i // 10 * 10})"
            )
        trace = SourceMap(vm).trace(3)
        self.assertEqual(trace["name"], "use")
        self.assertEqual(trace["calls"][0]["name"], "paint")
        self.assertEqual(trace["references"][0]["calls"], trace["calls"])

        # Escaping and non-ASCII values must count as actual XML bytes.
        src = TILES.replace("fill=#183e45;", 'fill=#183e45 data-label="花 & 禽";')
        src = src[:-1] + 'g! style="mix-blend-mode:screen" { use! #ra; }}'
        _, root, stats = self.optimized(src)
        self.assertEqual(stats["group_uses"], 80)
        self.assertEqual(root[-1][0][0].get("data-label"), "花 & 禽")
        self.assertEqual(root[-2].get("style"), "mix-blend-mode:screen")

    def test_child_order_and_internal_transforms_are_significant(self):
        # Reversed attributes still match. Reordered children and different
        # internal transforms must remain distinct.
        src = (
            TILES[:-1]
            + """
        g! {circle! fill=#183e45 cx=0 cy=0 r=4;
           g! {rect! -3 -3 5 5 fill=#d39138; circle! 0 0 1 fill=#b93924;}}
        g! {circle! 0 0 4 fill=#183e45;
           g! {circle! 0 0 1 fill=#b93924;rect! -3 -3 5 5 fill=#d39138;}}
        g! {circle! 0 0 4 fill=#183e45;
           g! transform="rotate(30)" {rect! -3 -3 5 5 fill=#d39138; circle! 0 0 1 fill=#b93924;}}
        }"""
        )
        _, root, stats = self.optimized(src)
        self.assertEqual(stats["group_uses"], 81)
        self.assertEqual(root[81].get("href"), "#rb")
        self.assertEqual(root[82][1][0].tag, f"{{{SVG}}}circle")
        self.assertEqual(root[83][1].get("transform"), "rotate(30)")

    def test_only_geometry_moves_to_path_definition(self):
        _, root, stats = self.optimized(document(PATHS))
        self.assertEqual((stats["path_defs"], stats["path_uses"]), (1, 100))
        self.assertEqual(root[-1][0].attrib, {"id": "ra", "d": CURVE})
        for i, use in enumerate(root[:-1]):
            self.assertEqual(use.get("stroke"), "red" if i % 2 else "blue")
            self.assertEqual(use.get("transform"), f"translate(0 {i})")
            self.assertEqual(float(use.get("opacity")), i / 100)

    def test_partial_palette_and_local_paint_server(self):
        src = document("defs! {linearGradient! id=ink;}" + STYLES.replace("#db8041", '"url(#ink)"'))
        _, root, stats = self.optimized(src)
        self.assertEqual(stats["style_rules"], 1)
        self.assertEqual(stats["style_bytes_saved"], stats["reuse_bytes_saved"])
        self.assertEqual(root[1].get("class"), root[2].get("class"))
        self.assertNotEqual(root[1].get("opacity"), root[2].get("opacity"))
        self.assertIn("stroke:url(#ink)", root[-1].text)
        self.assertNotIn("opacity", root[-1].text)

    def test_css_paths_only_for_explicit_target(self):
        src = document(LAYERS)
        for opts in (
            {},
            {"optimization": 1},
            {"optimization": 2},
            PORTABLE,
            {"optimization": 2, "optimize_2d": True},
        ):
            out = compile_svg(src, **opts)
            self.assertNotIn(b"var(--", out)
            if not opts.get("optimize_2d"):
                self.assertEqual(out, compile_svg(src))
        _, root, stats = self.optimized(src, CHROMIUM)
        self.assertEqual(stats["svg_target"], "chromium")
        self.assertEqual((stats["layer_defs"], stats["layer_uses"]), (1, 60))
        self.assertIn("--a:path('M1 0C", root[0].get("style"))
        self.assertIn("opacity:var(--", root[-1][0][2].get("style"))
        for opts in ({}, PORTABLE, {"optimization": 2}):
            with self.assertRaisesRegex(ValueError, "chromium"):
                Compiler(src, svg_target="chromium", **opts)
        with self.assertRaisesRegex(ValueError, "svg_target"):
            Compiler(src, svg_target="invalid")

    def test_css_injection_and_unsafe_documents(self):
        for clause in (
            "script!;",
            "style!;",
            "g! class=va;",
            "g! onload=x;",
            "foreignObject!;",
            'g! style="opacity:.5";',
            'g! style="mix-blend-mode:screen;fill:red";',
            'g! fill="var(--a)";',
            'use! href="other.svg#id";',
            "use! #missing;",
            "g! id=ra;",
        ):
            with self.subTest(clause=clause):
                src = TILES[:-1] + clause + "}"
                self.assertEqual(compile_svg(src, **CHROMIUM), compile_svg(src))
        for code in (
            LAYERS.replace("82 7", "82 7');fill:red;--x:('"),
            STYLES.replace("#db8041", '"red;opacity:0"'),
        ):
            out = compile_svg(document(code), **CHROMIUM)
            self.assertNotIn(b"var(--", out)
            self.assertNotIn(b"stroke:red;", out)
        # Valid path characters alone do not guarantee a complete path.
        malformed = document(LAYERS.replace("82 7", "82 7L"))
        out = compile_svg(malformed, **CHROMIUM)
        self.assertNotIn(b"var(--", out)
        self.assertIn(b'82 7L"', out)
        with self.assertRaises(VelaError) as error:
            compile_svg(malformed, strict_svg=True, **CHROMIUM)
        self.assertEqual(error.exception.code, "E_SVG_PATH")
        opaque = 'vela! 0.3;raw-svg! "<svg/>";'
        self.assertEqual(compile_svg(opaque, **CHROMIUM), b"<svg/>")

    def test_context_paint_preserves_authored_uses(self):
        for src in (
            CONTEXT,
            CONTEXT_STROKE,
            CONTEXT.replace("context-fill", '" Context-Stroke "'),
            CONTEXT.replace("fill=context-fill", "stroke=context-stroke"),
            CONTEXT.replace("context-fill", '"/*paint*/context-fill"'),
            CONTEXT_LAYERS,
            document(PATHS + "rect! 0 0 1 1 stroke=context-stroke;"),
        ):
            original = compile_svg(src)
            for opts in (PORTABLE, {**PORTABLE, "optimization": 2}, CHROMIUM):
                with self.subTest(src=src[:80], opts=opts):
                    vm = Compiler(src, strict_refs=True, strict_svg=True, **opts)
                    self.assertEqual(vm.compile(), original)
                    self.assertEqual(vm.svg_stats["reuse_bytes_saved"], 0)

        # A local paint server's name does not make its colour contextual.
        src = TILES.replace("circle! 0 0 1 id=ra;", "linearGradient! id=context-fill;")
        _, _, stats = self.optimized(src.replace("#183e45", '"url(#context-fill)"'))
        self.assertEqual(stats["group_uses"], 80)

    def test_gzip_rejection_is_atomic(self):
        # Repeated identical markup compresses well. This gzip regression
        # must leave the live nodes, counters and ID table untouched.
        src = document("g! {rect! 0 0 5 5;circle! 1 1 1;}" * 4)
        candidate = document("use! #ra;" * 4 + "defs! {g! id=ra {rect! 0 0 5 5;circle! 1 1 1;}}")
        original, proposed = compile_svg(src), compile_svg(candidate)
        self.assertLess(len(proposed), len(original))
        self.assertGreater(packed(proposed), packed(original))
        vm = Compiler(src, **PORTABLE)
        self.assertEqual(vm.compile(), original)
        self.assertEqual(vm.node_count, 13)
        self.assertFalse(vm.references.ids)
        self.assertFalse(vm.svg_stats["reuse_bytes_saved"])
        self.assertEqual(vm.svg_stats["reuse_gzip_bytes_saved"], 0)

    def test_budgets(self):
        base = Compiler(TILES)
        out = base.compile()
        self.assertEqual(compile_svg(TILES, limits=Limits(nodes=base.node_count), **PORTABLE), out)
        layers = document(LAYERS)
        limited = compile_svg(layers, limits=Limits(string=40), **CHROMIUM)
        self.assertNotIn(b"var(--", limited)
        with self.assertRaisesRegex(VelaError, "allocation"):
            compile_svg(TILES, limits=Limits(allocation=base.allocated + 10000), **PORTABLE)

    def test_cli_manifest_and_final_snapshot(self):
        with TemporaryDirectory() as folder, redirect_stdout(io.StringIO()):
            source = Path(folder) / "tiles.vela"
            source.write_text(TILES, encoding="utf8")
            manifest = Path(folder) / "tiles.json"
            self.assertEqual(
                main(
                    [
                        "check",
                        "--steps",
                        str(source),
                        "-O1",
                        "--optimize-2d",
                        "--svg-target",
                        "portable",
                        "--snapshot-dir",
                        folder,
                        "--manifest",
                        str(manifest),
                    ]
                ),
                0,
            )
            info = json.loads(manifest.read_text(encoding="utf8"))
            self.assertEqual(info["svg_optimization"]["group_uses"], 80)
            last = max(Path(folder).glob("[0-9]*.svg"))
            self.assertEqual(last.read_bytes(), compile_svg(TILES, **PORTABLE))

    @unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
    def test_context_paint_pixels(self):
        from PIL import Image

        # The outer use supplies red. Introducing a use inside #field would supply blue.
        for source, opts in (
            (CONTEXT, PORTABLE),
            (CONTEXT_STROKE, PORTABLE),
            (CONTEXT_LAYERS, CHROMIUM),
        ):
            with self.subTest(source=source[:80], opts=opts):
                base = Compiler(source)
                reference, _ = inspect_frames(base, base.compile(), [0], width=300, probe=0)
                if source == CONTEXT:
                    with Image.open(io.BytesIO(reference)) as image:
                        self.assertEqual(image.convert("RGBA").getpixel((20, 15)), (255, 0, 0, 255))
                vm = Compiler(source, **opts)
                _, report = inspect_frames(
                    vm, vm.compile(), [0], width=300, reference=reference, probe=0
                )
                self.assertEqual(report["changed_pixels"], 0)

    @unittest.skipUnless(AVAILABLE, "optional render dependencies and system Chromium")
    def test_pixels(self):
        for source, opts in (
            (TILES, PORTABLE),
            (document(PATHS), PORTABLE),
            (document(LAYERS), CHROMIUM),
            (document(STYLES), PORTABLE),
        ):
            with self.subTest(source=source[:80]):
                vm = Compiler(source, **opts)
                out = vm.compile()
                self.assertGreater(vm.svg_stats["reuse_bytes_saved"], 0)
                base = Compiler(source)
                reference, _ = inspect_frames(base, base.compile(), [0], probe=0)
                _, report = inspect_frames(vm, out, [0], reference=reference, probe=0)
                self.assertEqual(report["changed_pixels"], 0)
