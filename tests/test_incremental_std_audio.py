"""An event caches the waveform description and captures, never a filter cursor."""

import unittest
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import AudioOptions, Compiler
from vela.incremental import IncrementalCompiler

from .test_audio import BACKENDS

HEAD = '!vela 0.5;import {white,sine,sample,gain,pan,lowpass,delay} from "std:audio";'


class AudioBuildTests(unittest.TestCase):
    def check(self, directory, backend, body, rate=48000):
        options = dict(backend=backend, optimization=1, audio=AudioOptions(rate))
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
        svg { !sound 1 .01s $fx begin=.2; }
        """
        for backend in BACKENDS:
            with TemporaryDirectory() as root:
                def check(text, rate=48000):
                    return self.check(root, backend, text, rate)
                self.assertEqual(check(body), 0)
                self.assertEqual(check(body.replace("1 .01s", "2 .01s").replace("begin=.2", "begin=.7")), 1)
                self.assertEqual(check(body, 44100), 0)
                for old, new in (("a=.3", "a=.4"), ("900", "500"), (".35", ".4"), ("a-s","a+s")):
                    self.assertEqual(check(body.replace(old, new)), 0)
                with patch("vela.audio.extend.api.REVISION", 9999):
                    self.assertEqual(check(body), 0)

    def test_external_state_and_direct_reads(self):
        for backend in BACKENDS:
            for body in (
                """let hits=0; const fx=gain(s=>++hits/100,.5);
                svg {!sound 1ms $fx;circle $hits 0 1;}""",
                """const echo=delay(sample([.5]),1/sampleRate,0,1);
                svg {g {circle $(echo(0)) 0 1;} circle $(echo(1/sampleRate)) 0 1;}""",
            ):
                with TemporaryDirectory() as root:
                    for _ in range(2):
                        self.assertEqual(self.check(root, backend, body), 0)
