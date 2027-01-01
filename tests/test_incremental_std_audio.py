"""An event caches the waveform description and captures, never a filter cursor."""

import unittest
from tempfile import TemporaryDirectory

from vela import AudioOptions, Compiler
from vela.incremental import IncrementalCompiler

from .test_incremental import incompatible_cache


HEAD = 'vela! 0.5;import {pcm,white,sine,sample,gain,pan,lowpass,delay} from "std:audio";'


class AudioBuildTests(unittest.TestCase):
    def check(self, directory, body, rate=48000):
        options = dict(optimization=1, audio=AudioOptions(rate))
        src = HEAD + body
        full = Compiler(src, **options)
        build = IncrementalCompiler(src, directory, **options)
        self.assertEqual(full.compile(), build.compile())
        self.assertEqual(full.audio, build.audio)
        self.assertEqual((full.steps, full.allocated), (build.steps, build.allocated))
        build.store.commit()
        return build.store.stats["pcm_hits"]

    def test_schedule_and_graph_inputs(self):
        body = """
        const a=.3, data=[.25,.35];
        const fx=pan(lowpass(gain(sample(data),s=>a-s),900),.5);
        svg! { sound! $(pcm(.01s,fx,2)) track=1 begin=.2; }
        """
        with TemporaryDirectory() as root:
            def check(text, rate=48000):
                return self.check(root, text, rate)
            self.assertEqual(check(body), 0)
            self.assertEqual(check(body.replace("track=1", "track=2").replace("begin=.2", "begin=.7")), 1)
            self.assertEqual(check(body, 44100), 0)
            for old, new in (("a=.3", "a=.4"), ("900", "500"), (".35", ".4"), ("a-s","a+s")):
                self.assertEqual(check(body.replace(old, new)), 0)
            incompatible_cache(root)
            self.assertEqual(check(body), 0)

    def test_external_state_and_direct_reads(self):
        for body in (
            """let hits=0; const fx=gain(s=>++hits/100,.5);
            svg! {sound! $(pcm(1ms,fx));circle! $hits 0 1;}""",
            """const echo=delay(sample([.5]),1/sampleRate,0,1);
            svg! {g! {circle! $(echo(0)) 0 1;} circle! $(echo(1/sampleRate)) 0 1;}""",
        ):
            with TemporaryDirectory() as root:
                for _ in range(2):
                    self.assertEqual(self.check(root, body), 0)

    def test_reuse_within_and_between_builds(self):
        src = HEAD + """
        const w=lowpass(white(23),900);
        svg! {
            sound! $(pcm(10ms,gain(w,.1)));
            sound! $(pcm(8ms,gain(w,.1))) begin=.02;
            sound! $(pcm(6ms,gain(w,.2))) begin=.04;
        }"""
        with TemporaryDirectory() as root:
            def render(program, hits):
                ref = Compiler(program, numeric=False)
                build = IncrementalCompiler(program, root)
                svg = build.compile()
                self.assertEqual(ref.compile(), svg)
                self.assertEqual(ref.audio, build.audio)
                self.assertEqual((ref.steps, ref.allocated), (build.steps, build.allocated))
                build.store.commit()
                self.assertEqual(build.store.stats["pcm_hits"], hits)
                return build.manifest(svg)

            cold = render(src, 0)["wave_reuse"]
            self.assertEqual((cold["events"], cold["complete_hits"], cold["subgraph_hits"]), (3, 1, 1))
            self.assertNotIn("wave_reuse", render(src, 3))
            edited = render(src.replace(".2))", ".3))"), 2)["wave_reuse"]
            self.assertEqual((edited["events"], edited["subgraph_hits"]), (1, 0))
