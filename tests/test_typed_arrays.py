"""Typed values crossing the public Node bridge and incremental builds.

The Rust packed-data tests also exercise these values without Node installed.
"""

import shutil
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, FileModules
from vela.incremental import IncrementalCompiler


NODE = shutil.which("node")
if NODE and subprocess.run([NODE, "-e", "process.exit(require('node:module').registerHooks ? 0 : 1)"],
                           capture_output=True, timeout=10).returncode:
    NODE = None


@unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
class TypedArrayTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.entry = Path(folder.name, "main.vela")
        self.cache = Path(folder.name, "build")
        self.module = self.entry.with_name("arrays.mjs")

    def compare(self, source):
        self.entry.write_text(source, encoding="utf-8")
        kwargs = dict(filename=str(self.entry), modules=FileModules(self.entry), node=NODE)
        full = Compiler(source, **kwargs)
        inc = IncrementalCompiler(source, self.cache, **kwargs)
        expected = full.compile()
        self.assertEqual(inc.compile(), expected)
        self.assertEqual(inc.audio, full.audio)
        self.assertEqual((inc.steps, inc.allocated), (full.steps, full.allocated))
        inc.store.commit()
        return expected, inc.audio, inc.store.stats

    def test_visual_reuse_is_sensitive_to_element_type_and_aliases(self):
        source = """!vela 0.7;
            import {read} from "./arrays.mjs";
            const v=read();
            macro draw(x,y){g data-item=$(x[0]) data-eq=$(String(x===y));}
            svg {draw(v,OTHER);}
        """
        for kind, alias, expected in (("Uint32", True, 1065353216),
                                      ("Float32", True, 1), ("Float32", False, 1)):
            self.module.write_text(
                f"export const read=()=>new {kind}Array(new Uint32Array([1065353216]).buffer);",
                encoding="utf-8",
            )
            code = source.replace("OTHER", "v" if alias else "read()")
            for _ in range(2):
                svg, _, _ = self.compare(code)
                self.assertIn(f'data-item="{expected}"'.encode(), svg)
                self.assertIn(f'data-eq="{str(alias).lower()}"'.encode(), svg)

    def test_pcm_shape_format_and_bytes_are_fresh(self):
        source = """!vela 0.7;
            import {sample} from "std:audio";
            import {read} from "./arrays.mjs";
            const w=sample(read(),sampleRate,CHANNELS);
            svg { !sound $(2/sampleRate) $w; }
        """
        for kind, channels, first in (("Float32", 1, .25), ("Float32", 2, .25),
                                      ("Float64", 1, .25), ("Float32", 1, 0)):
            self.module.write_text(
                f"export const read=()=>new {kind}Array([{first},.5,-.25,.125]);",
                encoding="utf-8",
            )
            for _ in range(2):
                _, audio, _ = self.compare(source.replace("CHANNELS", str(channels)))
                samples = list(memoryview(audio.pcm).cast("f"))
                self.assertEqual(samples, [first, .5, -.25, .125] if channels == 2
                                 else [first, first, .5, .5])
