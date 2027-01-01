"""Project builds keep independent, verifiable source maps for both profiles."""

import json
import os
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory

from vela.__main__ import main


SOURCE = """vela! 0.5;
macro dot(x){circle! $x 0 1 fill=red;}
svg! { comment! "scene"; for(let i=0;i<3;i++){dot(i);} }"""


class BuildLocateTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(temp.name)
        self.entry = Path("src/my.art.vela")
        self.entry.parent.mkdir()
        self.entry.write_text(SOURCE, encoding="utf-8")
        self.svg = Path("build/src/my.art.svg")
        self.directory = self.svg.with_suffix("")
        self.mapping = self.directory / "build.map.json"

    def build(self, *args, status=0):
        with redirect_stderr(StringIO()) as err:
            result = main(["export", str(self.entry), *args])
        self.assertEqual(result, status, err.getvalue())

    def locate(self, svg, *args, error=None):
        with redirect_stderr(StringIO()) as err, redirect_stdout(StringIO()) as out:
            result = main(["locate", str(svg), *args, "--json-errors"])
        if error:
            self.assertEqual(result, 1, err.getvalue())
            diagnostic = json.loads(err.getvalue())
            self.assertEqual(diagnostic["code"], "E_LOCATE")
            self.assertIn(error, diagnostic["message"])
            self.assertEqual(out.getvalue(), "")
        else:
            self.assertEqual(result, 0, err.getvalue())
            return json.loads(out.getvalue())

    def test_default_map_and_cached_rebuild(self):
        self.build()
        target = self.locate(self.svg, "--index", "3")
        self.assertEqual((target["file"], target["line"]), (str(self.entry), 2))
        self.assertEqual(target["calls"][0]["args"], {"x": 2})
        self.assertEqual(target["loops"][0]["bindings"], {"i": 2})
        self.assertIn("fill", target["fields"])
        self.assertFalse(self.svg.with_suffix(".json").exists())
        compact = json.loads(self.mapping.read_bytes())
        self.assertNotIn("budget_used", compact)
        self.assertNotIn("audio", compact)
        self.assertEqual(len(compact["origins"]), 4)
        self.build("--manifest", "details.json")
        self.assertEqual(self.locate(self.svg.resolve(), "--path", "2"), target)
        self.assertEqual(self.locate(self.svg, "--manifest", "details.json", "--index", "3"), target)

    def test_project_root_alias_preserves_lookup_and_reserved_paths(self):
        self.build()
        svg = self.svg.resolve()
        reserved = (self.directory / "release.map.json").resolve()
        target = self.locate(self.svg, "--index", "3")
        # Exercise the real CLI paths without monkey-patching Python's getcwd.
        alias = Path.cwd() / "src" / ".."
        os.chdir(alias)
        for path in (self.svg, svg):
            with self.subTest(path=path):
                self.assertEqual(self.locate(path, "--index", "3"), target)
        self.build("--manifest", str(alias / self.directory / reserved.name), status=2)
        self.assertFalse(reserved.exists())

    def test_no_cache_and_release_keep_separate_maps(self):
        self.build("--no-cache")
        self.assertFalse((self.directory / "dep-graph.bin").exists())
        self.assertEqual(self.locate(self.svg, "--index", "1")["line"], 2)
        self.entry.write_text("// moved\n" + SOURCE, encoding="utf-8")
        self.build("--release", "--no-cache")
        release = Path("release/src/my.art.svg")
        self.assertEqual(list(release.parent.iterdir()), [release])
        self.assertEqual(self.locate(release, "--index", "1")["line"], 3)
        self.locate(self.svg, error="SHA-256")
        self.entry.write_text(SOURCE, encoding="utf-8")
        self.assertEqual(self.locate(self.svg, "--index", "1")["line"], 2)
        self.locate(release, error="SHA-256")
        self.assertEqual(main(["clean"]), 0)
        self.assertFalse(Path("release").exists())
        self.assertFalse(Path("build").exists())

    def test_program_locates_scoped_ids_without_the_original_sources(self):
        from vela.tools.locate import locate

        lib = Path("parts.vela")
        lib.write_bytes(b"vela! 0.9;\nexport macro dot(){circle! 1 2 3 id=light;}")
        self.entry.write_bytes(b'vela! 0.9; import {dot} from "../parts.vela";\n'
                               b'svg! {g! id=left {dot();} g! id=right {dot();}}')
        self.assertEqual(main(["build", str(self.entry), "--module-root", ".", "-o", "one.vprog"]), 0)
        program = Path("moved/scene.vprog")
        program.parent.mkdir()
        Path("one.vprog").rename(program)
        lib.unlink()
        self.entry.unlink()
        self.assertEqual(main(["export", str(program), "--manifest", "test.json"]), 0)
        svg = Path("build/moved/scene.svg")
        result = self.locate(svg, "--id", "right.light")
        self.assertEqual(result["program"], str(program))
        self.assertEqual((result["file"], result["line"]), ("parts.vela", 2))
        self.assertEqual(result["calls"][0]["file"], "src/my.art.vela")
        self.assertEqual(locate(svg, Path("test.json"), element_id="right.light"), result)
        self.locate(svg, "--id", "light", error="ambiguous")
        program.write_bytes(program.read_bytes() + b" ")
        self.locate(svg, "--id", "left.light", error="SHA-256")

    def test_module_hashes_and_macro_location(self):
        lib = Path("parts.vela")
        lib.write_bytes(b"vela! 0.5;\nexport macro dot(){circle! 1 2 3 id=light;}")
        self.entry.write_bytes(b'vela! 0.5; import {dot} from "../parts.vela";\nsvg! {dot();}')
        self.build("--module-root", ".")
        target = self.locate(self.svg, "--id", "light")
        self.assertEqual((target["file"], target["line"]), (str(lib.resolve()), 2))
        self.assertEqual(target["calls"][0]["file"], str(self.entry))
        lib.write_bytes(b"// moved\n" + lib.read_bytes())
        self.locate(self.svg, "--id", "light", error="parts.vela")

    def test_absolute_entry_and_modified_svg(self):
        self.entry = self.entry.resolve()
        self.entry.write_bytes(b'vela! 0.5; import {sine} from "std:audio"; svg! {circle! 0 0 $(sine(1)(.25));}')
        self.build("--no-imports")
        self.assertEqual(self.locate(self.svg, "--index", "1")["file"], str(self.entry))
        self.svg.write_bytes(self.svg.read_bytes() + b"\n")
        self.locate(self.svg, error="SHA-256")

    def test_edited_map_never_silently_uses_sibling_manifest(self):
        sibling = self.svg.with_suffix(".json")
        self.build("--manifest", str(sibling))
        target = self.locate(self.svg, "--index", "1")
        self.mapping.write_bytes(b"edited")
        self.locate(self.svg, error="SHA-256")
        self.assertEqual(self.locate(self.svg, "--index", "1", "--manifest", str(sibling)), target)
        self.build(status=2)
        self.svg.write_bytes(b"edited svg")
        self.locate(self.svg, "--manifest", str(sibling), error="SHA-256")
        self.assertEqual(main(["clean"]), 0)
        self.assertEqual(self.mapping.read_bytes(), b"edited")
        self.assertEqual(self.svg.read_bytes(), b"edited svg")
        self.assertTrue(sibling.is_file())

    def test_unrelated_entry_with_identical_svg_is_rejected(self):
        self.build()
        other = Path("build/src/other.svg")
        self.svg.rename(other)
        self.directory.rename(other.with_suffix(""))
        self.locate(other, error="does not match")

    def test_source_map_paths_are_reserved_and_not_followed(self):
        self.build()
        self.build("--manifest", str(self.directory / "release.map.json"), status=2)
        copy = self.mapping.replace("saved.json")
        self.locate(self.svg, error="File not found")
        try:
            self.mapping.symlink_to(copy.resolve())
        except OSError as exc:
            self.skipTest(str(exc))
        self.locate(self.svg, error="symbolic link")
        self.build(status=2)
        self.assertEqual(main(["clean"]), 0)
        self.assertTrue(self.mapping.is_symlink())
        self.assertTrue(copy.is_file())
