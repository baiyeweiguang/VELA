"""Audio units in expressions, formatting and rendered PCM."""

import unittest
from itertools import product

from vela import Compiler, VelaError, compile_media, compile_svg, format_source

from .test_audio import BACKENDS, document
from .test_execution import calculate


class AudioLiteralTests(unittest.TestCase):
    def test_decimal_forms_and_formatting(self):
        source = """!vela 0.4;
            const hz=12_000Hz, amp=.25aMP;
            svg raw=-6dB label=$("1amp") values=$([hz,amp,4.4e+2hZ,0DB,0x10db].join(","));"""
        expected = compile_svg(
            '!vela 0.4; svg raw="-6dB" label="1amp" values="12000,0.25,440,1,4315";'
        )
        for compact in (False, True):
            formatted = format_source(source, compact)
            self.assertIn("12_000Hz", formatted)
            self.assertEqual(format_source(formatted, compact), formatted)
            for backend in BACKENDS:
                self.assertEqual(compile_svg(formatted, backend=backend), expected)

    def test_decibel_sign_and_subtraction(self):
        values = calculate("", "[-6db,- 6dB,-(6Db),1-6db,1- -6db,+20DB,-0db,100db]")
        cut, boost = 10 ** (-6 / 20), 10 ** (6 / 20)
        expected = [cut, cut, -boost, 1 - boost, 1 - cut, 10, 1, 100000]
        for actual, target in zip(values.split(","), expected, strict=True):
            self.assertAlmostEqual(float(actual), target, places=14)

    def test_callback_and_graph_match_explicit_gain(self):
        reference = document("!sound 1ms $(s=>.5*10**(-6/20)*Math.sin(2*Math.PI*440*s));")
        callback = document("const f=440hz; !sound 1ms $(s=>.5amp*-6db*Math.sin(2*Math.PI*f*s));")
        graph = document("!sound 1ms $(gain(sine(440HZ),.5AMP*-6dB));", imports="gain,sine")
        expected = compile_media(reference, backend="python", numeric=False).audio.pcm
        for backend, numeric, source in product(BACKENDS, (False, True), (callback, graph)):
            with self.subTest(backend=backend, numeric=numeric, source=source):
                actual = compile_media(source, backend=backend, numeric=numeric)
                self.assertEqual(actual.audio.pcm, expected)

    def test_invalid_units_and_overflow(self):
        for literal in (
            "440 hz", "1/*gap*/amp", "6dbHz", ".5amp2", "1kHz", "0x10hz", "0b1db", "0o7amp",
            "1e309Hz", "1e309amp", "1e309dB", "-1e309db", "7000db",
        ):
            with self.subTest(literal=literal), self.assertRaises(VelaError) as caught:
                Compiler(document(f"const x={literal};")).check()
            self.assertEqual(caught.exception.code, "E_PARSE")
