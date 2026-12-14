"""Check the audio builtin against the windowed cosine sum, independently of the FFT."""

import json
import math
import unittest
from unittest.mock import patch

from vela import AudioOptions, Compiler, Limits, VelaError, compile_media, compile_svg
from vela.audio import noise
from vela.mdct import decode

from .test_audio import BACKENDS, samples


def inverse(hop, spectra):
    """Direct synthesis on the source grid, with the first window centered at zero."""
    pcm = {}
    for m, bins in spectra:
        for r in range(2 * hop):
            i = (m - 1) * hop + r
            if i >= 0:
                window = math.sin(math.pi * (r + .5) / (2 * hop))
                phase = math.pi * (r + .5 + hop / 2) / hop
                value = sum(a * math.cos(phase * (k + .5)) for k, a in bins.items())
                pcm[i] = pcm.get(i, 0) + window * value
    return pcm


def gain(db):
    return 10 ** (db / 20)


class MDCTTests(unittest.TestCase):
    def check_wave(self, data, spectra, length, rate=48000):
        source_rate, hop, _ = data[0]
        pcm = inverse(hop, spectra)
        source = f"""!vela 0.4;
            const voice=mdct({json.dumps(data)});
            svg {{ !sound 7 $({length}/sampleRate) $voice begin=$(2/sampleRate); }}"""
        media = compile_media(source, audio=AudioOptions(rate, tracks=(7,)))
        stereo = samples(media.audio)
        self.assertEqual(stereo[:2], [(0, 0), (0, 0)])
        self.assertEqual(len(stereo), length + 2)
        self.assertEqual(media.manifest["audio"]["events"][0]["channels"], 1)
        for n, (left, right) in enumerate(stereo[2:]):
            x = n * source_rate / rate
            i = int(x)
            y = (1 - (x - i)) * pcm.get(i, 0) + (x - i) * pcm.get(i + 1, 0)
            self.assertEqual(left, right)
            self.assertAlmostEqual(left, y, delta=5e-8, msg=f"sample {n}")

    def test_signed_runs_and_window_lengths(self):
        for hop in (1, 2, 7, 12, 25, 32, 160, 441, 512):
            with self.subTest(hop=hop):
                q = [((k * 5 + 1) % 7) - 3 for k in range(hop)]
                data = [[48000, hop, 3], [1, -36, [[-6, [0, *q]]]]]
                bins = {k: gain(-42) * v * abs(v) / 9 for k, v in enumerate(q)}
                self.check_wave(data, [(1, bins)], 2 * hop + 1)

    def test_groups_overlap_and_start_at_zero(self):
        data = [
            [16000, 8, 9],
            [0, -12, [[-3, [6, -9, 3], [0, 6]], [0], [1, [3, 9]]]],
            [1, -20, [[0, [1, 9]], [2, [3, -9]]]],
        ]
        spectra = [
            (0, {6: -gain(-15), 7: gain(-15) / 9, 0: gain(-15) * 4 / 9}),
            (2, {3: gain(-11)}), (1, {1: .1}), (2, {3: -gain(-18)}),
        ]
        for source_rate, out_rate in ((16000, 44100), (16000, 48000), (96000, 48000)):
            with self.subTest(source_rate=source_rate, out_rate=out_rate):
                data[0][0] = source_rate
                self.check_wave(data, spectra, 80, out_rate)

    def test_overlap_cancels_before_inverse_transform(self):
        # Each coefficient is finite, but transforming either group on its
        # own would overflow. Exercise both sparse and FFT-sized inputs.
        for hop in (4, 16):
            pos = [1, 6160, [[0, [0] + [1] * hop]]]
            neg = [1, 6160, [[0, [0] + [-1] * hop]]]
            quiet = [0, -20, [[0], [0, [0, 1]]]]
            with self.subTest(hop=hop):
                self.check_wave([[48000, hop, 1], pos, neg], [], 2 * hop)
                # Preserve a quiet contribution even if a partial sum overflows.
                self.check_wave([[48000, hop, 1], pos, quiet, pos, neg, neg],
                                [(1, {0: .1})], 2 * hop)

    def test_noise_fills_only_its_own_groups_empty_bins(self):
        # The first group's bin is occupied. The other group must still
        # contribute noise at that bin of the same absolute frame.
        data = [[48000, 4, 1],
                [1, -20, [[0, [2, 1]]], [[2, 3, [0, -6]]]],
                [0, -20, [], [[2, 3, [1, -6]]]]]
        value = .1 + math.copysign(gain(-26), noise(6, 42))
        self.check_wave(data, [(1, {2: value})], 8)

    def test_unrepresentable_bin_sum_reports_absolute_frame(self):
        src = """!vela 0.4;
            const g=[7,6160,[[0,[2,1]]]];
            const f=mdct([[48000,4,1],g,g]);
            svg;"""
        with self.assertRaises(VelaError) as exc:
            compile_svg(src)
        self.assertEqual(exc.exception.code, "E_TYPE")
        self.assertEqual(exc.exception.details["mdct_absolute_frame"], 7)
        self.assertEqual(exc.exception.details["mdct_bin"], 2)

    def test_absolute_frame_and_combined_db_limits(self):
        maximum = 2**53 - 1
        src = f"!vela 0.4; const f=mdct([[1,1,1],[{maximum - 1},0,[[0],[0,[0,1]]]]]);"
        self.assertIn(b'x="-0.707', compile_svg(src + f"svg x=$(f({maximum}));"))
        for group in (
            f"[{maximum},0,[[0],[0]]]",
            f"[{maximum},0,[],[[0,1,[1,0]]]]",
            "[0,-1e308,[[-1e308,[0,1]]]]",
            "[0,-1e308,[],[[0,1,[0,-1e308]]]]",
        ):
            with self.subTest(group=group):
                with self.assertRaises(VelaError) as exc:
                    compile_svg(f"!vela 0.4; const f=mdct([[1,1,1],[0,0,[]],{group}]); svg;")
                self.assertEqual(exc.exception.code, "E_TYPE")
                self.assertEqual(exc.exception.details["mdct_group"], 1)

    def test_noise_interpolates_db_and_fills_only_empty_bins(self):
        # The first band outlasts frames. The second has just one control point.
        bands = [[5, 8, [2, -8]], [1, 5, [0, -2], [2, -10], [3, -30]]]
        data = [[16000, 8, 4], [2, -16, [[-4, [1, 0, -2]]], bands]]
        spectra = []
        for i, db in enumerate((-2, -6, -10, -30)):
            m = 2 + i
            bins = {} if i else {2: -.025}
            for lo, hi, level in [(1, 5, db)] + ([(5, 8, -8)] if i == 2 else []):
                row = {k: noise(m * 8 + k, 42) for k in range(lo, hi) if k not in bins}
                norm = math.hypot(*row.values())
                bins.update({k: x / norm * gain(-16 + level) for k, x in row.items()})
            spectra.append((m, bins))
        self.check_wave(data, spectra, 160)

    def test_snapshot_reuse_and_callbacks(self):
        src = """!vela 0.4;
        const run=[0,4], data=[[48000,4,4],[1,-18,[[0,run]]]];
        const f=mdct(data);
        run[1]=-4;
        const g=mdct(data);
        data.pop();
        svg kind=$(typeof f) empty=$(mdct(data)(0)) {
          !sound 1 $(8/sampleRate) $f;
          !sound 2 $(8/sampleRate) $((s,n)=>[g(s),f(s,n)]) begin=$(8/sampleRate);
        }"""
        baseline = None
        for backend in BACKENDS:
            for level in (0, 1, 2):
                media = compile_media(src, backend=backend, optimization=level)
                self.assertIn(b'kind="function" empty="0"', media.svg)
                wave = samples(media.audio)
                self.assertGreater(media.manifest["audio"]["peak"], 0)
                self.assertEqual(wave[8:], [(-x, x) for x, _ in wave[:8]])
                if baseline is None:
                    baseline = media.audio
                self.assertEqual(media.audio, baseline)

    def test_sparse_groups_and_independent_noise(self):
        src = """!vela 0.4;
        const bands=[[0,3,[0,-6]],[4,8,[100000000,-12]]];
        const f=mdct([[48000,8,9],[0,-16,[],bands],[200000000,0,[[0,[0,9]]]]]);
        svg { !sound .5ms $f; }"""
        result = None
        for seed in (1, 2):
            vm = Compiler(src, seed=seed, limits=Limits(steps=2000, allocation=50000))
            vm.compile()
            self.assertEqual(vm.random_calls, 0)
            self.assertGreater(vm.audio_stats["peak"], 0)
            self.assertEqual(samples(vm.audio)[8:], [(0, 0)] * 16)
            if result is not None:
                self.assertEqual(vm.audio, result)
            result = vm.audio

    def test_wave_time_and_duration(self):
        prefix = """!vela 0.4;
            const f=mdct([[48000,8,9],[1,-12,[[0,[3,9,-3]]]]]); """
        for backend in BACKENDS:
            media = compile_media(prefix + """
                svg before=$(f(-1)) after=$(f(1)) {
                  !sound $(3/sampleRate) $f;
                  !sound $(3/sampleRate) $((s,n)=>f(s,100)) begin=$(3/sampleRate);
                }""", backend=backend)
            self.assertIn(b'before="0" after="0"', media.svg)
            wave = samples(media.audio)
            self.assertEqual(len(wave), 6)
            self.assertEqual(wave[:3], wave[3:])
            self.assertTrue(any(x for x, _ in wave))
            for arg in ("", "null", "NaN", "Infinity", "'1'"):
                with self.subTest(backend=backend, arg=arg), self.assertRaises(VelaError) as exc:
                    compile_svg(prefix + f"svg x=$(f({arg}));", backend=backend)
                self.assertEqual(exc.exception.code, "E_TYPE")

    def test_no_implicit_peak_normalization(self):
        src = """!vela 0.4;
            const f=mdct([[48000,8,9],[1,24,[[0,[3,9]]]]]);
            svg { !sound 3 1ms $f; }"""
        with self.assertRaises(VelaError) as exc:
            compile_media(src)
        self.assertEqual(exc.exception.code, "E_AUDIO_CLIP")
        self.assertEqual(exc.exception.details["track"], 3)
        self.assertEqual(compile_media(src, audio=AudioOptions(tracks=(1,))).audio.pcm, bytes(48 * 8))

    def test_version_shadowing_and_read_only_binding(self):
        for version in ("0.2", "0.3", "0.4"):
            prefix = f"!vela {version};"
            svg = compile_svg(prefix + "svg kind=$(typeof mdct);")
            self.assertIn(b'"function"' if version == "0.4" else b'"undefined"', svg)
            self.assertIn(b'x="3"', compile_svg(prefix + "const mdct=3;svg x=$mdct;"))
        with self.assertRaises(VelaError) as exc:
            compile_svg("!vela 0.4; mdct=42; svg;")
        self.assertEqual(exc.exception.code, "E_TYPE")

    def test_bad_data_rejected_at_construction(self):
        invalid = [
            "", "null", "[]", "[[1,1,1]],1", "[[1,2]]", "[[1,0,9]]", "[[1,2,1.5]]",
            "[[false,4,9]]", "[[1,4,Infinity]]", "[[1,4,1,1]]",
        ]
        invalid += [f"[[16000,4,9],{g}]" for g in (
            "1", "[0,0]", "[0,0,[],[],[]]", "[-1,0,[]]", "[0,NaN,[]]", "[0,0,{}]",
            "[0,0,[[]]]", "[0,0,[['1']]]", "[0,0,[[0,[1]]]]", "[0,0,[[0,[0,10]]]]",
            "[0,0,[[0,[0,-10]]]]", "[0,0,[[0,[3,1,2]]]]", "[0,0,[[0,[0,.1]]]]",
            "[0,0,[[0,[1,0,0],[2,1]]]]", "[0,1e30,[[0,[0,1]]]]", "[0,0,[],null]",
            "[0,0,[],[[1,2]]]", "[0,0,[],[[1,5,[0,1]]]]", "[0,0,[],[[1,1,[0,0]]]]",
            "[0,0,[],[[0,2,[0,0],[0,1]]]]", "[0,0,[],[[0,2,[0,0]],[1,4,[0,0]]]]",
            "[0,0,[],[[1,2,[.5,0]]]]", "[0,0,[],[[1,2,[0,Infinity]]]]",
        )]
        for args in invalid:
            with self.subTest(args=args), self.assertRaises(VelaError) as exc:
                compile_svg(f"!vela 0.4; const f=mdct({args}); svg;")
            self.assertEqual(exc.exception.code, "E_TYPE")
            self.assertEqual(exc.exception.stack[-1][0], "mdct")

    def test_budget_checks_expansion_before_allocation(self):
        for data, limits, metric in (
            ("[[1,1000000000,1],[0,0,[[0,[0,1]]]]]", Limits(), "array"),
            ("[[1,8,1],[0,0,[],[[0,8,[0,0],[100000000,0]]]]]", Limits(), "steps"),
        ):
            with self.subTest(metric=metric), self.assertRaises(VelaError) as exc:
                compile_svg(f"!vela 0.4; const wave=mdct({data}); svg;", limits=limits)
            self.assertEqual(exc.exception.code, "E_BUDGET")
            self.assertEqual(exc.exception.details["budget"]["metric"], metric)

    def test_lazy_transform_is_charged_only_when_used(self):
        src = "!vela 0.4; const wave=mdct([[1,512,1],[0,0,[[0,[0,1]]]]]);"
        limits = Limits(allocation=50000)
        compile_svg(src + "svg { !sound 1s $wave; }", limits=limits)
        for body in ("svg x=$(wave(0));", "svg { !sound 1ms $wave; }"):
            with self.subTest(body=body), self.assertRaises(VelaError) as exc:
                compile_media(src + body, limits=limits)
            self.assertEqual(exc.exception.details["budget"]["metric"], "allocation")
            self.assertEqual(exc.exception.details["mdct_absolute_frame"], 0)

    def test_lazy_transform_is_cached_and_visual_reads_get_real_data(self):
        prefix = """!vela 0.4;
            const a=[0,4], bands=[[1,4,[0,-15]]];
            const f=mdct([[48000,4,4],[1,-18,[[0,a]],bands]]);
        """
        change = "a[1]=-4; bands[0][2][1]=10;"
        visual = "svg x=$(f(0)) y=$(f(1/48000)) { !sound 1ms $f; }"
        for backend in BACKENDS:
            expected = compile_media(prefix + visual, backend=backend)
            with patch("vela.mdct.decode", wraps=decode) as decoder:
                compile_svg(prefix + "svg { !sound 1ms $f; circle $sampleRate 2 3; }", backend=backend)
                decoder.assert_not_called()
                result = compile_svg(prefix + change + visual, backend=backend)
                self.assertEqual(result, expected.svg)
                self.assertEqual(decoder.call_count, 1)
                media = compile_media(prefix + change + visual, backend=backend)
                self.assertEqual(media.audio, expected.audio)
                self.assertEqual(decoder.call_count, 2)
