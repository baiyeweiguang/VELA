"""CLI lookup against final, unmodified SVG files and their compiler manifests."""

import json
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
        args = ["compile", str(self.entry), "-o", str(self.svg), "--manifest", str(self.manifest)]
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

    def test_dom_indices_and_macro_trace(self):
        source = """!vela 0.5;
macro pad(i){
  g id=$("key-"+i) xmlns:s="http://www.w3.org/2000/svg" {
    !comment "invisible"; text {|🎵|} !cdata "x";
    g { !text "琴"; s:rect 1 2 3 4; }
  }
}
macro keys(){for(let i=0;i<2;i++){pad(i);}}
!pi example "skip";
svg {
  script {|throw Error("no browser");|}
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
        self.assertEqual((result["line"], result["column"]), (5, 20))
        self.assertEqual([(c["name"], c["line"]) for c in result["calls"]], [("keys", 12), ("pad", 8)])
        self.assertEqual(self.svg.read_bytes(), before)

    def test_module_root_and_custom_manifest(self):
        self.entry = self.root / "src" / "entry.vela"
        self.entry.parent.mkdir()
        lib = self.root / "lib.vela"
        lib.write_bytes(b'!vela 0.5;\nexport macro lamp(){circle 1 2 3 xml:id=lit;}')
        self.manifest = self.root / "project.json"
        self.compile('!vela 0.5;\nimport {lamp} from "../lib.vela";\nsvg {lamp();}',
                     "--module-root", str(self.root))
        args = ("--manifest", str(self.manifest), "--id", "lit")
        result = self.lookup(*args)
        self.assertEqual((result["file"], result["line"]), (str(lib), 2))
        self.assertEqual((result["calls"][0]["file"], result["calls"][0]["line"]), (str(self.entry), 3))
        lib.write_bytes(b"// edited\n" + lib.read_bytes())
        self.assertIn("lib.vela", self.lookup(*args, error=True))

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
        self.compile("!vela 0.5; svg { g id=a; circle id=a; }")
        self.assertEqual(self.lookup("--path", "1")["name"], "circle")
        self.assertIn("is ambiguous", self.lookup("--id", "a", error=True))
        self.assertIn("No element found", self.lookup("--id", "missing", error=True))
        for args in (("--path", "0", "0"),
                     ("--path", "-1"), ("--index", "3"), ("--index", "-1")):
            with self.subTest(args=args):
                self.lookup(*args, error=True)
        self.compile('!vela 0.5; !raw-svg "<svg/>";')
        self.assertIn("!raw-svg", self.lookup(error=True))

    def test_stale_and_malformed_inputs(self):
        self.compile("!vela 0.5; svg { circle; }")
        self.svg.write_bytes(self.svg.read_bytes() + b"\n")
        self.assertIn("output.svg", self.lookup(error=True))
        self.compile("!vela 0.5; svg { circle; }")
        self.entry.write_bytes(b"!vela 0.5; svg;")
        self.assertIn("entry.vela", self.lookup(error=True))
        meta = json.loads(self.manifest.read_bytes())
        meta["origins"][1]["name"] = "rect"
        for data in (json.dumps(meta), "{}", "{"):
            self.manifest.write_text(data, encoding="utf-8")
            self.lookup(error=True)
        self.manifest.unlink()
        self.assertIn("--manifest", self.lookup(error=True))
