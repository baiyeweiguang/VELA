"""Public Python bindings use the standalone compiler and its data formats."""

import hashlib
import unittest
import wave
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import vela
from vela.svg.model import Attribute


class PythonApiTests(unittest.TestCase):
    def test_profile_3d_is_opt_in(self):
        source = 'vela! 0.6;import * as d from "std:3d";svg!{d.scene! camera=$({orbit:90}) {d.line! $({x1:0,y1:0,z1:0,x2:1,y2:1,z2:1});}}'
        normal = vela.Compiler(source)
        profile = vela.Compiler(source, profile3d=True)
        self.assertEqual(normal.compile(), profile.compile())
        self.assertEqual(normal.steps, profile.steps)
        self.assertIsNone(normal.backend3d.timings)
        times = profile.backend3d.timings
        self.assertEqual(set(times), {"collect", "kernel", "assemble"})
        self.assertTrue(all(seconds >= 0 for seconds in times.values()))

    def test_parse_edit_and_serialize(self):
        source = 'vela! 0.6;svg! {g! {circle! 3 4 2;} text! { characters! "A&B"; }}'
        doc = vela.parse(source)
        self.assertEqual(vela.serialize(doc), vela.compile_svg(source))
        group, text = doc.nodes[0].children
        group.attributes.append(Attribute("id", "new", 0))
        self.assertIn(b'<g id="new">', vela.serialize(doc))
        self.assertIn(b"A&amp;B", vela.serialize(doc))
        self.assertEqual(text.children[0].value, "A&B")
        imported = vela.import_svg(vela.serialize(doc))
        self.assertEqual(vela.compile_svg(imported), vela.serialize(doc))

    def test_parsing_is_separate_from_evaluation(self):
        source = 'vela! 0.6;import {x as number} from "./values.vela";svg! data-v=$number;'
        parser = vela.Parser(source)
        block = parser.parse()
        self.assertEqual(block.code[-1].kind, "element")
        self.assertEqual(parser.imports[0].path, "./values.vela")
        self.assertEqual(parser.version, "0.6")
        modules = {"values.vela": "vela! 0.6;export const x=7;"}
        original = vela.compile_svg(source, modules=modules)
        compact = vela.format_source(source, compact=True)
        self.assertEqual(vela.compile_svg(compact, modules=modules), original)
        self.assertIn(b'data-v="7"', original)
        with self.assertRaises(vela.VelaError) as missing:
            vela.compile_svg(source)
        self.assertEqual(missing.exception.code, "E_IMPORT_DISABLED")

    def test_deep_parser_blocks_keep_their_siblings(self):
        depth = 1500
        source = "vela! 0.7;svg!{" + "g!{" * depth + "circle!;" + "}rect!;" * depth + "}"
        tree = vela.Parser(source).parse()
        body = tree.code[0].args[2]
        for _ in range(depth):
            group, sibling = body.code
            self.assertEqual(sibling.args[0].value, "rect")
            body = group.args[2]
        self.assertEqual(body.code[0].args[0].value, "circle")

    def test_project_capability_and_manifest(self):
        source = 'vela! 0.6;import {x} from "./values.vela";svg! data-v=$x;'
        with TemporaryDirectory() as root:
            entry = Path(root, "entry.vela")
            entry.write_text(source, encoding="utf-8")
            Path(root, "values.vela").write_text("vela! 0.6;export const x=9;", encoding="utf-8")
            vm = vela.Compiler(source, modules=vela.FileModules(entry))
            svg = vm.compile()
        self.assertIn(b'data-v="9"', svg)
        manifest = vm.manifest(svg)
        self.assertEqual(manifest["vm"]["used"], "rust")
        self.assertEqual(manifest["output_sha256"], hashlib.sha256(svg).hexdigest())
        self.assertEqual(manifest["budget_used"]["modules"], 1)

    def test_observation_precedes_later_failure(self):
        rows = []
        source = "vela! 0.6;macro paint(){circle! 1 2 3;}svg!{paint();missing();}"
        with self.assertRaises(vela.VelaError) as caught:
            vela.compile_svg(source, observe=rows.append)
        self.assertEqual(caught.exception.code, "E_NAME")
        self.assertEqual(rows[0].name, "paint")
        self.assertEqual(rows[0].nodes[0].attributes["r"], "3")

    def test_optimizer_uses_selected_counter_and_propagates_errors(self):
        source = "vela! 0.7; svg! { circle!  1  2  3; }"
        with patch("vela.tools.token_count.tokenizer", return_value=(len, {})):
            shorter = vela.optimize(source)
        self.assertLess(len(shorter), len(source))
        self.assertEqual(vela.compile_svg(shorter), vela.compile_svg(source))

        marker = LookupError("counter failed")

        def fail(text):
            raise marker

        with patch("vela.tools.token_count.tokenizer", return_value=(fail, {})):
            with self.assertRaises(LookupError) as caught:
                vela.optimize(source)
        self.assertIs(caught.exception, marker)

    def test_step_snapshots_and_python_exceptions(self):
        source = "vela! 0.6;svg!{circle! 3 4 2;rect! 0 0 5 5;}"
        snapshots = []

        def record(event, document):
            if event["kind"] == "node":
                snapshots.append(vela.serialize(document))

        output = vela.compile_svg(source, on_step=record)
        self.assertIn(b"<circle", snapshots[0])
        self.assertNotIn(b"<rect", snapshots[0])
        self.assertEqual(snapshots[-1], output)

        marker = LookupError("cancel from caller")

        def stop(*args):
            raise marker

        for option in ("on_step", "cancel"):
            with self.subTest(option=option), self.assertRaises(LookupError) as caught:
                vela.compile_svg(source, **{option: stop})
            self.assertIs(caught.exception, marker)

    def test_error_locations_and_budget(self):
        source = "vela! 0.6;\nsvg! {\n  missing();\n}"
        with self.assertRaises(vela.VelaError) as caught:
            vela.compile_svg(source, filename="bad.vela")
        diagnostic = caught.exception.diagnostic()
        self.assertEqual(diagnostic["file"], "bad.vela")
        self.assertEqual(diagnostic["line"], 3)
        self.assertEqual(diagnostic["snippet"], "  missing();")
        with self.assertRaises(vela.VelaError) as canceled:
            vela.compile_svg("vela! 0.6;svg!;", cancel=lambda: True)
        self.assertEqual(canceled.exception.code, "E_BUDGET")
        with self.assertRaises(vela.VelaError) as limited:
            vela.compile_svg(source, limits=vela.Limits(source_bytes=2))
        self.assertEqual(limited.exception.details["budget"]["metric"], "source_bytes")

    def test_native_audio_and_file_export(self):
        media = vela.compile_media('vela! 0.6;import {pcm} from "std:audio";svg! "0 0 10 10" {sound! $(pcm(1ms,s=>.25));}')
        self.assertEqual(media.audio.frames, 48)
        self.assertEqual(media.timing.kind, "static")
        self.assertEqual(media.audio.pcm, b"\x00\x00\x80\x3e" * 96)
        with TemporaryDirectory() as root:
            path = Path(root, "out")
            report = vela.export_assets(media, path)
            self.assertEqual(path.with_suffix(".svg").read_bytes(), media.svg)
            self.assertEqual(report.audio_frames, 48)
            with wave.open(str(path.with_suffix(".wav")), "rb") as wav:
                self.assertEqual(wav.getnframes(), 48)
                self.assertEqual(wav.getnchannels(), 2)


if __name__ == "__main__":
    unittest.main()
