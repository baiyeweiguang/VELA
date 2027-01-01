"""Editing hints must describe the current inputs, including after cache replay."""

import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, VelaError
from vela.incremental import IncrementalCompiler
from vela.preview import SourceMap
from vela.tools.locate import locate

from .test_motion import BACKENDS


class ProvenanceTests(unittest.TestCase):
    def test_static_paths_survive_cache_replay_and_offline_lookup(self):
        source = """vela! 0.7;
          const items=[{x:3,y:4,color:"red",𐐀:6}], theme={panel:{fill:"blue",stroke:"black"}};
          macro draw(f){circle! $(f.x) $(f["y"]) $f["𐐀"] ...$(theme.panel) fill=$(items[0].color);}
          svg!{draw(items[0]);}
        """
        # Both spellings share an AST. Reuse it after the expression positions change.
        edited = source.replace("$(f.x)", "$f.x").replace("...$(theme.panel)", "...$theme.panel")
        edited = edited.replace("$(items[0].color)", "$items[0].color")
        edited = edited.replace('["𐐀"]', r'["\uD801\uDC00"]')
        for backend in BACKENDS:
            with self.subTest(backend=backend), TemporaryDirectory() as directory:
                file = Path(directory) / "fish.vela"
                for text in (source, edited):
                    vm = IncrementalCompiler(text, file.parent, backend=backend)
                    svg = vm.compile()
                    vm.store.commit()
                self.assertEqual(vm.store.stats["macro_hits"], 1)
                fresh = Compiler(edited, backend=backend)
                self.assertEqual(fresh.compile(), svg)
                fields = SourceMap(vm).summary(1)["fields"]
                self.assertEqual(fields, SourceMap(fresh).summary(1)["fields"])
                self.assertEqual(fields["cx"]["path"], "f.x")
                self.assertEqual(fields["cy"]["path"], "f.y")
                self.assertEqual(fields["r"]["path"], "f.𐐀")
                self.assertEqual(fields["fill"]["path"], "items[0].color")
                self.assertEqual(fields["fill"]["overrides"], 1)
                self.assertEqual(fields["stroke"]["path"], "theme.panel")
                self.assertNotIn("binding", fields["stroke"])
                file.write_bytes(edited.encode())
                doc = file.with_suffix(".svg")
                doc.write_bytes(svg)
                meta = dict(vm.manifest(svg), source=str(file))
                file.with_suffix(".json").write_text(json.dumps(meta), encoding="utf-8")
                self.assertEqual(locate(doc, index=1)["fields"], fields)

    def test_paths_use_constant_keys_after_literal_decoding(self):
        # 0 dB parses as numeric gain 1. Use the actual property, not the source digits.
        source = """vela! 0.7;
          const rows=[{x:3},{x:4}];
          svg!{circle! $((rows[(0db)])["x"]) $(rows[0]?.x) 5 data-label="$rows[0].x";}
        """
        for backend in BACKENDS:
            vm = Compiler(source, backend=backend)
            self.assertIn(b'cx="4"', vm.compile())
            fields = SourceMap(vm).summary(1)["fields"]
            self.assertEqual(fields["cx"]["path"], "rows[1].x")
            self.assertNotIn("path", fields["cy"])
            self.assertNotIn("path", fields["data-label"])

    def test_paths_skip_computed_reads_and_never_repeat_side_effects(self):
        source = """vela! 0.7;
          const f={x:3,"a.b":4}, rows=[f];
          let i=0;
          function read(){return f;}
          svg!{
            circle! $(rows[i++].x) $(read().x) $(f?.x)
              data-key=$(f["a.b"]) data-value=$(f.x+1) data-i=$i;
          }
        """
        for backend in BACKENDS:
            vm = Compiler(source, backend=backend)
            self.assertIn(b'data-i="1"', vm.compile())
            fields = SourceMap(vm).summary(1)["fields"]
            self.assertFalse(any("path" in info for info in fields.values()))
            self.assertEqual(fields["data-i"]["binding"], "i")

    def test_paths_are_bounded_and_never_truncated(self):
        name = "a" * 94
        source = f"""vela! 0.7;
          const f={{{name}:3,{name}b:4}};
          svg!{{circle! $(f.{name}) $(f.{name}b) 5;}}
        """
        vm = Compiler(source, backend="rust")
        vm.compile()
        fields = SourceMap(vm).summary(1)["fields"]
        self.assertEqual(fields["cx"]["path"], f"f.{name}")
        self.assertNotIn("path", fields["cy"])

    def test_paths_keep_safe_indices_and_keyword_properties(self):
        source = """vela! 0.7;
          const box={"9007199254740991":2, "9007199254740992":4, if:6};
          svg!{circle! $box[9007199254740991] $box[9007199254740992] $box.if;}
        """
        vm = Compiler(source)
        vm.compile()
        fields = SourceMap(vm).summary(1)["fields"]
        self.assertEqual(fields["cx"]["path"], "box[9007199254740991]")
        self.assertNotIn("path", fields["cy"])
        self.assertEqual(fields["r"]["path"], "box.if")

    def test_expansion_count_survives_2d_group_sharing(self):
        from .test_svg_reuse import PORTABLE, TILES

        vm = Compiler(TILES, **PORTABLE)
        vm.compile()
        mapping = SourceMap(vm)
        child = next(i for i, node in enumerate(mapping.nodes)
                     if node.local == "circle" and node.offset == TILES.index("circle! 0 0 4"))
        self.assertEqual(mapping.summary(child)["instances"], 80)
        self.assertEqual(mapping.summary(4)["calls"][0]["args"], {"x": 15, "y": 5})

    def test_siblings_store_their_shared_macro_arguments_once(self):
        source = """vela! 0.5;
        macro row(label){for(let i=0;i<100;i++){circle! $i 5 2;}}
        svg!{row("shared");}"""
        vm = Compiler(source)
        data = vm.manifest(vm.compile())["inspection"]
        self.assertEqual(len(data["frames"]), 101)
        self.assertEqual(data["frames"][0], [0, {"args": {"label": "shared"}}])
        self.assertTrue(all(parent == 1 for parent, values in data["frames"][1:]))

    def test_named_positional_and_spread_sources(self):
        source = """vela! 0.5;
          const ink={fill:"red",stroke:"black"};
          macro window(x,w,light="gold"){
            rect! $x 10 $w 12 ...$ink fill=$light;
          }
          macro car(n){window(1,10);window(12,10,n===1?"blue":"pink");}
          svg!{car(1);car(2);}
        """
        for backend in BACKENDS:
            vm = Compiler(source, backend=backend)
            svg = vm.compile()
            mapping = SourceMap(vm)
            result = mapping.summary(2)
            self.assertEqual(result["instances"], 4)
            self.assertEqual(result["callsite_instances"], 2)
            self.assertEqual(result["calls"][0]["args"], {"n": 1})
            self.assertEqual(result["calls"][1]["args"], {"x": 12, "w": 10, "light": "blue"})
            self.assertEqual(mapping.summary(1)["calls"][1]["args"]["light"], "gold")
            fields = result["fields"]
            self.assertEqual(fields["width"]["kind"], "positional")
            self.assertEqual(fields["width"]["binding"], "w")
            self.assertEqual(fields["fill"]["kind"], "named")
            self.assertEqual(fields["fill"]["overrides"], 1)
            self.assertEqual(fields["fill"]["offset"], source.index("fill=$light"))
            self.assertEqual(fields["stroke"]["kind"], "spread")
            self.assertEqual(fields["stroke"]["binding"], "ink")
            self.assertNotEqual(result["instance"], mapping.summary(4)["instance"])
            with TemporaryDirectory() as path:
                file = Path(path) / "scene.vela"
                file.write_bytes(source.encode("utf-8"))
                doc = file.with_suffix(".svg")
                doc.write_bytes(svg)
                meta = dict(vm.manifest(svg), source=str(file))
                manifest = file.with_suffix(".json")
                manifest.write_text(json.dumps(meta), encoding="utf-8")
                offline = locate(doc, index=2)
                self.assertEqual(offline["fields"], fields)
                self.assertEqual(offline["calls"][1]["args"]["light"], "blue")
                self.assertEqual(offline["instance"], result["instance"])
                # A damaged parent link must fail without following a cycle.
                meta["inspection"]["frames"][0][0] = 1
                manifest.write_text(json.dumps(meta), encoding="utf-8")
                with self.assertRaises(VelaError) as invalid:
                    locate(doc, index=2)
                self.assertEqual(invalid.exception.code, "E_LOCATE")
                del meta["inspection"]
                manifest.write_text(json.dumps(meta), encoding="utf-8")
                self.assertNotIn("instance", locate(doc, index=2))

    def test_capture_precedes_mutation_and_skips_large_or_recursive_data(self):
        source = """vela! 0.5;
          macro paint(k,huge,data,fn){
            k++;
            circle! $k 0 1;
          }
          const cyclic=[];cyclic[0]=cyclic;
          svg!{paint(2,"LONG",cyclic,t=>t);}
        """.replace("LONG", "x"*200)
        for backend in BACKENDS:
            vm = Compiler(source, backend=backend)
            svg = vm.compile()
            self.assertIn(b'cx="3"', svg)
            self.assertEqual(SourceMap(vm).summary(1)["calls"][0]["args"], {"k": 2})
            json.dumps(vm.manifest(svg), allow_nan=False)

    def test_reused_macro_does_not_replay_callers_loop_or_stale_offsets(self):
        src = """vela! 0.5;
        macro dot(x){circle! $x 100 4;}
        svg!{for(let i=0;i<100;i++){dot(i%2);}}"""
        for backend in BACKENDS:
            with TemporaryDirectory() as directory:
                for text in (src, "\n\n"+src):
                    vm = IncrementalCompiler(text, Path(directory), backend=backend)
                    svg = vm.compile()
                    vm.store.commit()
                fresh = Compiler(text, backend=backend)
                self.assertEqual(fresh.compile(), svg)
                self.assertEqual(vm.manifest(svg)["inspection"], fresh.manifest(svg)["inspection"])
                self.assertGreater(vm.store.stats["macro_hits"], 0)
                point = SourceMap(vm).summary(37)
                self.assertEqual(point["instances"], 100)
                self.assertEqual(point["loops"][0]["index"], 36)
                self.assertEqual(point["loops"][0]["bindings"], {"i": 36})
                self.assertEqual(point["fields"]["cx"]["offset"], text.index("$x")+1)

    def test_projection_rebinds_arguments_when_geometry_is_unchanged(self):
        src = """vela! 0.5;
          import * as d from "std:3d";
          macro mark(n){d.point! $({x:0,y:0,z:0}) $({r:1,fill:"blue"});}
          svg! "0 0 100 100" {d.scene! {mark(1);}}
        """
        for backend in BACKENDS:
            with TemporaryDirectory() as directory:
                for text in (src, src.replace("mark(1)", "mark(2)")):
                    vm = IncrementalCompiler(text, Path(directory), backend=backend)
                    vm.compile()
                    vm.store.commit()
                self.assertEqual(vm.store.stats["projection_hits"], 1)
                result = SourceMap(vm).summary(1)
                self.assertEqual(result["calls"][0]["args"], {"n": 2})
                self.assertEqual(result["fields"]["r"]["offset"], text.index("r:1"))
