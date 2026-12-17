"""Packed PCM should use the same event, direct-read and DSP paths as arrays."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler
from vela.modules import FileModules

from .test_audio import BACKENDS, samples
from .test_typed_arrays import NODE
from .test_std_audio import IMPORT


class PackedAudioTests(unittest.TestCase):
    @unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
    def test_node_subarrays_and_stateful_control(self):
        source = "!vela 0.5;" + IMPORT + """
            import {mono,stereoPCM} from "./pcm.mjs";
            const a=sample(mono()), b=sample(stereoPCM(),undefined,2);
            let hits=0;
            svg {
                !sound $(3/sampleRate) $(gain(mix(a,b),()=>++hits/4));
                circle $hits 0 1;
            }
        """
        with TemporaryDirectory() as directory:
            entry = Path(directory, "main.vela")
            entry.write_text(source)
            entry.with_name("pcm.mjs").write_text("""
                export const mono = () => new Float64Array([8,.25,.5,8]).subarray(1,3);
                export const stereoPCM = () => new Float32Array([8,.25,-.25,.5,0,8]).subarray(1,5);
            """)
            for engine in BACKENDS:
                vm = Compiler(source, filename=str(entry), modules=FileModules(entry), backend=engine, node=NODE)
                self.assertIn(b'cx="3"', vm.compile())
                self.assertEqual(samples(vm.audio), [(.125, 0), (.5, .25), (0, 0)])
