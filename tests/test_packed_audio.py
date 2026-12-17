"""Packed PCM should use the same event, direct-read and DSP paths as arrays."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import AudioOptions, Compiler, Limits, VelaError
from vela.audio import backend
from vela.audio.extend.api import invoke
from vela.modules import FileModules
from vela.vm.binary import TypedArray
from vela.vm.runtime import Cell

from .test_audio import BACKENDS, samples
from .test_node_bridge import NODE
from .test_std_audio import IMPORT, scene
from .test_typed_arrays import typed


def compiler(body, pcm, **options):
    vm = Compiler(scene(body), **options)
    vm.globals["pcm"] = Cell(pcm)
    return vm


class PackedAudioTests(unittest.TestCase):
    def test_interleaved_resampling_direct_reads_and_render_budget(self):
        body = """
            const w=sample(pcm,24000,2), dt=1/sampleRate;
            !sound $(5*dt) $w;
            circle $(w(-dt)[0]) $(w(dt)[0]) $(w(3*dt)[1]);
        """
        for kind in ("f", "d"):
            pcm = typed(kind, [.5, -.5, 0, .5])
            for engine in BACKENDS:
                with self.subTest(kind=kind, engine=engine):
                    ref = compiler(body, pcm, backend=engine, cancel=lambda: False)
                    fast = compiler(body, pcm, backend=engine)
                    svg = ref.compile()
                    self.assertIn(b'cx="0" cy="0.25" r="0.25"', svg)
                    self.assertEqual(fast.compile(), svg)
                    self.assertEqual(samples(ref.audio), [(.5, -.5), (.25, 0), (0, .5), (0, .25), (0, 0)])
                    self.assertEqual(fast.audio, ref.audio)
                    self.assertEqual((fast.steps, fast.allocated), (ref.steps, ref.allocated))
                    self.assertEqual(fast.audio_stats["optimized_events"], int(getattr(backend.module, "packed_pcm", False)))

    def test_mono_defaults_and_double_precision_in_graph(self):
        pcm = typed("d", [.5 + 2**-30, .5] * 256)
        body = """
            const w=sample(pcm), delta=mix(w,s=>-.5);
            !sound $(pcm.length/sampleRate) $(gain(delta,2**29));
            circle $((w(0)-.5)*2**30) 0 1;
        """
        for rate in (44100, 48000):
            for engine in BACKENDS:
                vm = compiler(body, pcm, backend=engine, audio=AudioOptions(rate))
                self.assertIn(b'cx="1"', vm.compile())
                self.assertEqual(samples(vm.audio), [(.5, .5), (0, 0)] * 256)

    def test_large_input_borrows_storage_with_an_older_renderer(self):
        pcm = TypedArray("f", bytes(4_000_000))
        vm = Compiler("", limits=Limits(allocation=4096))
        with patch.object(backend, "module", object()):
            for channels, shape in ((1., (1_000_000,)), (2., (500_000, 2))):
                wave = invoke(vm, "std:audio.sample", [pcm, 48000., channels], 0)
                self.assertIs(wave.data.obj, pcm.data)
                self.assertTrue(wave.data.readonly)
                self.assertEqual(wave.data.shape, shape)
            vm = compiler("!sound $(2/sampleRate) $(sample(pcm,undefined,2));", pcm,
                          limits=Limits(allocation=20000))
            vm.compile()
            self.assertEqual(samples(vm.audio), [(0, 0)] * 2)

    def test_invalid_inputs_checked_even_in_visual_only_builds(self):
        pcm = typed("f", [1, 0])
        cases = [
            ("sample(pcm)", typed("d", [])),
            ("sample(pcm)", typed("H", [1, 0])),
            ("sample(pcm)", typed("I", [1, 0])),
            ("sample(pcm,44100,2)", typed("f", [1])),
            ("sample(pcm,44100,1)", [1.]),
            ("sample(pcm,44100,2)", [[1., 0.]]),
        ]
        for expr in ("sample(pcm,0)", "sample(pcm,1,2,1)", "envelope(pcm)",
                     "hz()", "amp(1e308)", "hz(1e308)", "db(1,2)"):
            cases.append((expr, pcm))
        for channels in ("0", "3", "1.5", "true", "null", "NaN"):
            cases.append((f"sample(pcm,undefined,{channels})", pcm))
        for expr, data in cases:
            with self.subTest(expr=expr, data=data), self.assertRaises(VelaError) as caught:
                compiler(f"!sound 1ms $({expr});", data).compile(svg_only=True)
            self.assertEqual(caught.exception.code, "E_TYPE")

    def test_float32_range_error_has_frame_and_channel(self):
        vm = compiler("!sound 1ms $(sample(pcm,undefined,2));", typed("d", [.25, .5, 0, 1e60]))
        with self.assertRaises(VelaError) as caught:
            vm.compile()
        self.assertEqual(caught.exception.code, "E_AUDIO_SAMPLE")
        self.assertEqual(caught.exception.details["sample_index"], 1)
        self.assertEqual(caught.exception.details["channel"], 1)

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
