"""CLI lookup against final, unmodified SVG files and their compiler manifests."""

import hashlib
import json
import os
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler
from vela.__main__ import main
from vela.preview import SourceMap

from .test_svg_reuse import PORTABLE, TILES


class LocateTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.entry = self.root / "entry.vela"
        self.svg = self.root / "output.svg"
        self.manifest = self.svg.with_suffix(".json")

    def compile(self, source, *options):
        self.entry.write_bytes(source.encode())
        args = ["export", str(self.entry), "-o", str(self.svg), "--manifest", str(self.manifest)]
        with redirect_stderr(StringIO()) as err:
            result = main([*args, *options])
        self.assertEqual(result, 0, err.getvalue())

    def lookup(self, *args, error=False):
        out, err = StringIO(), StringIO()
        with redirect_stdout(out), redirect_stderr(err), patch.object(
            Compiler, "compile", side_effect=AssertionError("locate must not recompile")
        ):
            result = main(["locate", str(self.svg), *args, "--json-errors"])
        self.assertEqual(result, int(error), err.getvalue())
        if error:
            self.assertEqual(out.getvalue(), "")
            diagnostic = json.loads(err.getvalue())
            self.assertEqual(diagnostic["code"], "E_LOCATE")
            return diagnostic["message"]
        self.assertEqual(err.getvalue(), "")
        return json.loads(out.getvalue())

    def test_generated_track_points_to_the_transform_expression(self):
        self.compile("""vela! 0.9;
svg! {
  g! id=pedal
    transform=$(rotate(keyframes(time,[[0,0],[.5,30],[2,90]]))) {}
}""")
        self.assertNotIn("animation", self.lookup("--id", "pedal"))
        result = self.lookup("--id", "pedal", "--path", "0")
        self.assertEqual(result["line"], 4)
        self.assertEqual(result["animation"], {
            "attributeName": "transform", "type": "rotate", "keyframes": 3,
            "keyTimes": "0;0.25;1", "dur": "2s",
        })

    def test_group_paths_disambiguate_reused_ids(self):
        self.compile("""vela! 0.9;
macro wheel() {circle! 0 0 2 id=hub;}
svg! {
  g! id=front {wheel();}
  g! id=rear {wheel();}
}""")
        self.assertIn("ambiguous", self.lookup("--id", "hub", error=True))
        result = self.lookup("--id", "rear.hub")
        self.assertEqual(result, self.lookup("--id", "rear--hub"))
        self.assertEqual([c["line"] for c in result["calls"]], [5])

    def test_emission_and_construction_are_both_locatable(self):
        self.compile("""vela! 0.9;
function dot(x){fragment{circle! $x 2 1;}}
const first=dot(24);
svg! {
  emit! $first;
  emit! $first;
}""")
        for index, line in (("1", 5), ("2", 6)):
            result = self.lookup("--index", index)
            call, = result["calls"]
            self.assertEqual(call["emit"]["line"], line)
            self.assertEqual(call["line"], 3)
            self.assertEqual(call["args"]["x"], 24)
            self.assertEqual(result["fields"]["cx"]["argument"]["line"], 3)

    def test_dom_indices_and_macro_trace(self):
        source = """vela! 0.5;
macro pad(i){
  g! id=$("key-"+i) xmlns:s="http://www.w3.org/2000/svg" {
    comment! "invisible"; text! {|🎵|} cdata! "x";
    g! { characters! "琴"; s:rect! 1 2 3 4; }
  }
}
macro keys(){for(let i=0;i<2;i++){pad(i);}}
pi! example "skip";
svg! {
  script! {|throw Error("no browser");|}
  keys();
}""".replace("\n", "\r\n")
        self.compile(source)
        before = self.svg.read_bytes()
        self.assertEqual(self.lookup()["index"], 0)
        self.assertEqual(self.lookup("--id", "key-1")["index"], 6)
        result = self.lookup("--id", "key-1", "--path", "1", "0")
        self.assertEqual(result, self.lookup("--index", "9"))
        self.assertEqual(result, self.lookup("--path", "2", "1", "0"))
        self.assertEqual(result, self.lookup("--index", "6", "--path", "1", "0"))
        self.assertEqual(result["file"], str(self.entry))
        self.assertEqual(result["name"], "s:rect")
        self.assertEqual(result["offset"], source.index("s:rect"))
        self.assertEqual((result["line"], result["column"]), (5, 27))
        self.assertEqual([(c["name"], c["line"]) for c in result["calls"]], [("keys", 12), ("pad", 8)])
        self.assertEqual(self.svg.read_bytes(), before)

    def test_module_root_and_custom_manifest(self):
        self.entry = self.root / "src" / "entry.vela"
        self.entry.parent.mkdir()
        lib = self.root / "lib.vela"
        lib.write_bytes(b'vela! 0.5;\nexport macro lamp(){circle! 1 2 3 xml:id=lit;}')
        self.manifest = self.root / "project.json"
        self.compile('vela! 0.5;\nimport {lamp} from "../lib.vela";\nsvg! {lamp();}',
                     "--module-root", str(self.root))
        args = ("--manifest", str(self.manifest), "--id", "lit")
        result = self.lookup(*args)
        self.assertEqual((result["file"], result["line"]), (str(lib), 2))
        self.assertEqual((result["calls"][0]["file"], result["calls"][0]["line"]), (str(self.entry), 3))
        original = self.manifest.read_bytes()
        meta = json.loads(original)
        for path in (str(lib), self.entry.parent.name + "/../lib.vela"):
            with self.subTest(path=path):
                meta["sources"][1]["path"] = path
                self.manifest.write_text(json.dumps(meta), encoding="utf-8")
                self.assertIn("Invalid module path", self.lookup(*args, error=True))
        self.manifest.write_bytes(original)
        lib.write_bytes(b"// edited\n" + lib.read_bytes())
        self.assertIn("lib.vela", self.lookup(*args, error=True))
        meta = json.loads(self.manifest.read_bytes())
        meta["sources"][0]["path"] = str(self.entry)
        self.manifest.write_text(json.dumps(meta), encoding="utf-8")
        self.assertIn("module path", self.lookup(*args, error=True))

    def test_standard_module_without_file_imports(self):
        source = """vela! 0.5;
import {sine} from "std:audio";
macro dot(){circle! 1 2 $(sine(1)(.25)) id=t;}
svg! {dot();}"""
        child = self.root / "child"
        child.mkdir()
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(child)
        for entry in (self.entry, Path("../entry.vela")):
            with self.subTest(entry=entry):
                self.entry = entry
                self.compile(source, "--no-imports")
                trace = self.lookup("--id", "t")
                self.assertEqual((trace["file"], trace["line"]), (str(entry), 3))
                frame, = trace["calls"]
                self.assertEqual((frame["file"], frame["name"], frame["line"]), (str(entry), "dot", 4))
                meta = json.loads(self.manifest.read_bytes())
                meta["sources"][0]["sha256"] = "0" * 64
                self.manifest.write_text(json.dumps(meta), encoding="utf-8")
                self.assertIn("module path", self.lookup("--id", "t", error=True))

    def test_xml_fifth_edition_names(self):
        source = """vela! 0.5;
pi! "𠀀" "<ignored/>";
svg! "xmlns:𠀀"="urn:example" {
  comment! "<𠀀/>"; cdata! "<𠀀/>";
  g! id=group {
    "𠀀:℘"! "𠀀:𠀀"="光𠀀" xml:id="光𠀀 & ℘";
    "_f0a08080"! id=other;
  }
}"""
        self.compile(source)
        before = self.svg.read_bytes()
        result = self.lookup("--id", "光𠀀 & ℘")
        self.assertEqual(result, self.lookup("--id", "group", "--path", "0"))
        self.assertEqual(result, self.lookup("--index", "2"))
        self.assertEqual((result["name"], result["id"], result["line"]), ("𠀀:℘", "光𠀀 & ℘", 6))
        self.assertEqual(self.lookup("--id", "other")["name"], "_f0a08080")
        self.assertEqual(self.svg.read_bytes(), before)

    def test_dtd_rejected_after_non_ascii_pi(self):
        self.compile('vela! 0.5; pi! "𠀀" ""; svg!;')
        data = self.svg.read_bytes().replace(b"<svg", b"<!DOCTYPE svg><svg")
        self.svg.write_bytes(data)
        meta = json.loads(self.manifest.read_bytes())
        meta["output_sha256"] = hashlib.sha256(data).hexdigest()
        self.manifest.write_text(json.dumps(meta), encoding="utf-8")
        self.assertIn("DTD", self.lookup(error=True))

    def test_optimized_instances_match_render_indices(self):
        self.compile(TILES, "-O1", "--optimize-2d")
        vm = Compiler(TILES, **PORTABLE)
        self.assertEqual(vm.compile(), self.svg.read_bytes())
        trace = SourceMap(vm).summary(3)
        trace["file"] = str(self.entry)
        for frame in trace["calls"]:
            frame["file"] = str(self.entry)
        self.assertEqual(trace["name"], "use")
        self.assertEqual(self.lookup("--index", "3"), trace)

    def test_invalid_or_ambiguous_targets(self):
        self.compile("vela! 0.5; svg! { g! id=a; circle! id=a; }")
        self.assertEqual(self.lookup("--path", "1")["name"], "circle")
        self.assertIn("is ambiguous", self.lookup("--id", "a", error=True))
        self.assertIn("No element found", self.lookup("--id", "missing", error=True))
        for args in (("--path", "0", "0"),
                     ("--path", "-1"), ("--index", "3"), ("--index", "-1")):
            with self.subTest(args=args):
                self.lookup(*args, error=True)
        self.compile('vela! 0.5; raw-svg! "<svg/>";')
        self.assertIn("raw-svg!", self.lookup(error=True))

    def test_stale_and_malformed_inputs(self):
        self.compile("vela! 0.5; svg! { circle!; }")
        self.svg.write_bytes(self.svg.read_bytes() + b"\n")
        self.assertIn("output.svg", self.lookup(error=True))
        self.compile("vela! 0.5; svg! { circle!; }")
        self.entry.write_bytes(b"vela! 0.5; svg!;")
        self.assertIn("entry.vela", self.lookup(error=True))
        meta = json.loads(self.manifest.read_bytes())
        meta["origins"][1]["name"] = "rect"
        for data in (json.dumps(meta), "{}", "{"):
            self.manifest.write_text(data, encoding="utf-8")
            self.lookup(error=True)
        self.manifest.unlink()
        self.assertIn("--manifest", self.lookup(error=True))
