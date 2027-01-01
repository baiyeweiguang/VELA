"""Run with LEGACY_VELA=/absolute/path/to/frozen/vela python3 -m unittest discover tools/migration."""
import os
import base64
import hashlib
import json
import zlib
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from migrate import convert, inputs, parse, unpack

CLI = Path(os.environ["LEGACY_VELA"]).resolve()


class Migration(unittest.TestCase):
    def migrate(self, body):
        source = "!vela 0.9;\n"+body
        return convert(source, parse(CLI, source))

    def test_tokens(self):
        src = '''// !verify { circle 0 0 0; }
const x="!emit f; }", ok=true;
function f(){ const a=!ok, b=a!==ok, c=b!==ok; 7; }
element Dot(x){ /* } */ circle $x 2 1; }
svg "0 0 20 20" { title {|!params }|} Dot 2; !emit Dot(4); }
!verify artifact { @lamp(1).x = 10; }'''
        r = self.migrate(src)
        out = r["source"]
        self.assertIn("function Dot(x){ fragment { /* } */ circle! $x 2 1; } }", out)
        self.assertIn("verify! artifact { @lamp(1).x = 10; }", out)
        self.assertIn("title! {|!params }|} Dot! 2; emit! $(Dot(4));", out)
        self.assertIn("\n".join(src.splitlines()[:3]), out)
        for e in r["edits"]:
            self.assertTrue(out.startswith(e["new"], e["output_offset"]))

    def test_characters_and_svg_text(self):
        r = self.migrate('svg { text 4 9 { !text "a"; tspan {| b|} !text $label; } }')
        self.assertIn('text! 4 9 { characters! "a"; tspan! {| b|} characters! $label;', r["source"])

    def test_field_spread_is_not_js_spread(self):
        r = self.migrate('const p={...base}; svg ...theme.pen ...({...p}) { g ...arr[i++]; }')
        self.assertIn('const p={...base}; svg! ...$theme.pen ...$({...p}) { g! ...$arr[i++]; }', r["source"])

    def test_calls(self):
        r = self.migrate('''function p(x){return x;}
element Row(children){}
svg "0 0 100 100" {
    p(3); Row { if(true){p(4);} p(5); }
}''')
        self.assertIn("p(3); Row! { if(true){emit! $(p(4));} emit! $(p(5)); }", r["source"])
        self.assertEqual([x["collected"] for x in r["calls"]], [False, True, True])

    def test_blocked(self):
        r = self.migrate('svg "0 0 20 20" {\n  !space3d { !camera 0 0 1; }\n}')
        self.assertIsNone(r["source"])
        self.assertEqual([(a["line"], a["column"]) for a in r["issues"]], [(3, 3), (3, 14)])

    def test_trivia_xml_and_ambiguity(self):
        r = self.migrate('''const ok=true, a=!ok;
svg { "class"; title {=| !verify { } | = } |=} }
!verify /* keep */ { 1 = 1; }''')
        self.assertIn('"class"!;', r["source"])
        self.assertIn("{=| !verify { } | = } |=}", r["source"])
        self.assertIn("verify! /* keep */", r["source"])
        ambiguous = self.migrate("svg { unresolved { value(); } }")
        self.assertIsNone(ambiguous["source"])
        self.assertIn("collector", ambiguous["issues"][0]["reason"])

    def test_camera_and_surface_diagnostics(self):
        r = self.migrate('''svg {
  const p=camera .project([1,2,3]);
  !space3d { g transform="rotateY(15)" { plane 0 0 0 1 1 { rect 0 0 1 1; } } }
}''')
        self.assertIsNone(r["source"])
        self.assertEqual([e["line"] for e in r["issues"]], [3, 4, 4, 4])
        self.assertIn("textured surface", r["issues"][-1]["reason"])

    def test_literal_projection(self):
        scene = '!space3d eye="0 0 10" fx=100 fy=100 { point 1 0 0 r=3 fill=red; }'
        out = self.migrate('svg "0 0 100 100" {'+scene+'}')["source"]
        self.assertIn('import * as d3 from "std:3d";', out)
        self.assertIn('d3.scene! camera=$({"eye":"0 0 10","fx":100,"fy":100})', out)
        self.assertIn('d3.point! $({"x":1,"y":0,"z":0,"r":3,"fill":"red"});', out)
        self.assertNotIn("space3d!", out)
        self.assertIsNone(self.migrate('svg {'+scene+scene+'}')["source"])
        self.assertIsNone(self.migrate('svg {'+scene.replace("point 1", "point $x")+'}')["source"])

    def test_bad_archive_context(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp, "a.vprog")
            for name in ("../lib.vela", "/abs.vela", "a//b.vela", "C:\\bad.vela"):
                data = {"name": name, "source": "!vela 0.9;"}
                encoded = base64.b64encode(zlib.compress(json.dumps(data).encode()))
                checksum = hashlib.sha256(encoded).hexdigest()
                path.write_bytes(f"VELA/0.9.0/unit-1 {checksum}\n".encode()+encoded)
                with self.assertRaisesRegex(ValueError, "unsafe"):
                    inputs(path)

    def test_lexical_collector(self):
        ambiguous = self.migrate('import {a} from lib; svg {a {item(1);}}')
        self.assertIsNone(ambiguous["source"])
        for name in ("a", "Row"):
            body = ("function item(x){return x;} element NAME(children){circle $children.length 2 3;}"
                    "svg {NAME {item(1);}}").replace("NAME", name)
            self.assertIn("emit! $(item(1))", self.migrate(body)["source"])
            candidate = os.environ.get("CANDIDATE_VELA")
            if not candidate:
                continue
            with TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root/"main.vela").write_text("!vela 0.9; "+body)
                expected = subprocess.check_output([CLI, "export", "main.vela", "-o", "-"], cwd=root)
                self.assertIn(b'cx="1"', expected)
                for kind, flags in (("unit", ["--unit"]), ("linked", [])):
                    subprocess.run([CLI, "build", *flags, "main.vela", "-o", "old.vprog"], cwd=root, check=True)
                    subprocess.run(["python3", str(Path(__file__).with_name("migrate.py").resolve()),
                                    "old.vprog", "--legacy", CLI, "--candidate", candidate, "--out", kind],
                                   cwd=root, check=True, capture_output=True)
                    archive = root/kind/"rebuilt.vprog"
                    if flags:
                        subprocess.run([candidate, "link", archive, "-o", "all.vprog"], cwd=root, check=True)
                        archive = root/"all.vprog"
                    self.assertEqual(subprocess.check_output([candidate, "export", archive, "--no-imports",
                                                              "-o", "-"], cwd=root), expected)

    def test_packages(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            sources = {"main.vela": '!vela 0.9; import {n} from lib; svg "0 0 10 10" { circle $n 2 3; }',
                       "lib.vela": "!vela 0.9; export const n=5;"}
            for name, src in sources.items():
                (root/name).write_text(src)
            for opt, kind in [(["--unit"], "unit-1"), ([], "linked-1")]:
                subprocess.run([CLI, "build", *opt, "main.vela", "--module-root", ".",
                                "-o", "app.vprog"], cwd=root, check=True)
                path = root/"app.vprog"
                self.assertEqual(inputs(path), (kind, {"main.vela": sources["main.vela"]} if opt else sources))
                with self.assertRaisesRegex(ValueError, "checksum"):
                    unpack(path.read_bytes()+b"x")
                out = root/kind
                command = ["python3", __file__.replace("test_migrate", "migrate"),
                           "--legacy", CLI, path, "--out", out]
                candidate = os.environ.get("CANDIDATE_VELA")
                if candidate:
                    command.extend(["--candidate", str(Path(candidate).resolve())])
                subprocess.run(command, check=True, capture_output=True)
                if candidate:
                    expected = "unit-2" if opt else "linked-2"
                    self.assertTrue((out/"rebuilt.vprog").read_bytes().startswith(
                        f"VELA/0.9.0/{expected} ".encode()))

                self.assertIn("circle! $n", (out/"main.vela").read_text())
                self.assertEqual((root/"main.vela").read_text(), sources["main.vela"])
            if os.environ.get("CANDIDATE_VELA"):
                candidate = Path(os.environ["CANDIDATE_VELA"]).resolve()
                subprocess.run([candidate, "build", "--unit", "lib.vela", "-o", "lib.vprog"],
                               cwd=root/"linked-1", check=True)
                subprocess.run([candidate, "link", "unit-1/rebuilt.vprog", "linked-1/lib.vprog",
                                "-o", "joined.vprog"], cwd=root, check=True)
                self.assertEqual((root/"joined.vprog").read_bytes(),
                                 (root/"linked-1/rebuilt.vprog").read_bytes())
