"""Public std:audio contracts, reference samples and optimized graph execution."""

import math
import struct
import unittest
from itertools import product

from vela import AudioOptions, Compiler, Limits, VelaError, compile_media, compile_svg, format_source

from .test_audio import BACKENDS, noise, samples
from .test_modules import HEADER

NAMES = (
    "pcm", "sine", "saw", "square", "triangle", "noise", "white", "pink", "sample", "read", "mdct",
    "fade", "envelope", "gain", "mix", "pan", "stereo",
    "lowpass", "highpass", "bandpass", "notch", "delay", "reverb",
)
IMPORT = f'import {{{", ".join(NAMES)}}} from "std:audio";\n'


def scene(body):
    return HEADER + IMPORT + "svg! {" + body + "}"


class StandardAudioTests(unittest.TestCase):
    def render(self, body, rate=48000):
        """VM choice and numeric optimizations must preserve effects, PCM and budgets."""
        expected = None
        for backend in BACKENDS:
            for level, numeric in product((0, 1), (False, True)):
                result = compile_media(
                    scene(body), backend=backend, optimization=level, numeric=numeric,
                    audio=AudioOptions(rate), seed=42,
                )
                actual = result.svg, result.audio, result.manifest["budget_used"]
                if expected is None:
                    expected = actual
                self.assertEqual(expected, actual, (backend, level, numeric, rate))
        return samples(result.audio)

    def test_exports(self):
        Compiler(scene("")).check()
        for name in ("hz", "amp", "db", "adsr", "distort", "limit", "compress", "unknown"):
            src = HEADER + f'import {{{name}}} from "std:audio"; svg!;'
            with self.subTest(name=name), self.assertRaises(VelaError) as caught:
                Compiler(src).check()
            self.assertEqual(caught.exception.code, "E_EXPORT")
            self.assertEqual(caught.exception.offset, src.index(name))

    def test_import_alias_and_transitive_initialization(self):
        main = HEADER + 'import {pcm} from "std:audio";import {ping} from tones; svg!{sound! $(pcm(.125ms,ping));}'
        lib = HEADER + """import {sine as tone, gain} from 'std:audio';
            export const ping=gain(tone(440),.25);"""
        for backend in BACKENDS:
            media = compile_media(main, modules={"tones.vela": format_source(lib, compact=True)},
                                  backend=backend)
            for n, (l, r) in enumerate(samples(media.audio)):
                self.assertEqual(l, r)
                self.assertAlmostEqual(l, .25 * math.sin(math.tau * 440 * n / 48000))
        vm = Compiler(HEADER + 'import {} from "std:audio";svg!;', limits=Limits(modules=0))
        vm.compile()
        self.assertEqual(len(vm.sources.files), 1)
        for body, code in (
            ('import {sine} from "std:audio"; sine=1; svg!;', "E_TYPE"),
            ('svg! data-x=$(noise(0));', "E_NAME"),
            ('svg! data-x=$(mdct([[48000,4,1]]));', "E_NAME"),
        ):
            with self.subTest(body=body), self.assertRaises(VelaError) as caught:
                compile_svg(HEADER + body)
            self.assertEqual(caught.exception.code, code)

    def test_frequency_integration_at_both_rates(self):
        # Switching to zero Hz freezes the accumulated phase at a quarter cycle.
        for rate in (44100, 48000):
            pcm = self.render("""
                const tone=sine((s,n)=>n<2?sampleRate/8:0);
                sound! $(pcm(6/sampleRate,tone));
            """, rate)
            self.assertEqual(pcm[0], (0, 0))
            self.assertAlmostEqual(pcm[1][0], math.sqrt(.5))
            self.assertEqual(pcm[2:], [(1, 1)] * 4)

    def test_oscillator_discontinuities_and_corner_smoothing(self):
        pcm = self.render("""
            const f=sampleRate/8;
            sound! $(pcm(8/sampleRate,stereo(saw(f),square(f)),2));
            sound! $(pcm(8/sampleRate,triangle(f))) begin=$(8/sampleRate);
        """)
        self.assertEqual([x for x, _ in pcm[:8]], [0, -.75, -.5, -.25, 0, .25, .5, .75])
        self.assertEqual([y for _, y in pcm[:8]], [0, 1, 1, 1, 0, -1, -1, -1])
        for (x, _), expected in zip(pcm[8:], [-5 / 6, -.5, 0, .5, 5 / 6, .5, 0, -.5]):
            self.assertAlmostEqual(x, expected)

    def test_indexed_noise_is_independent_of_random_stream(self):
        body = "sound! $(pcm(1ms,white(7))); sound! $(pcm(1ms,pink(7))) begin=1ms;"
        pcm = self.render(body)
        expected = b"".join(struct.pack("<ff", noise(n, 7), noise(n, 7)) for n in range(48))
        self.assertEqual(pcm[:48], list(struct.iter_unpack("<ff", expected)))
        self.assertNotEqual(pcm[:48], pcm[48:])
        media = compile_media(scene(body), seed=103)
        self.assertEqual(media.manifest["random_calls"], 0)
        self.assertEqual(samples(media.audio), pcm)

    def test_envelopes_and_pcm_snapshot_inputs(self):
        pcm = self.render("""
            const dt=1/sampleRate, points=[[dt,-1],[3*dt,1]];
            const data=[[.5,-.5],[0,.5]];
            const p=envelope(points), wave=sample(data,24000);
            points[0][1]=0; data[0][0]=0;
            sound! $(pcm(5*dt,p));
            sound! $(pcm(5*dt,wave,2)) begin=$(5*dt);
        """)
        for (l, r), expected in zip(pcm, [-1, -1, 0, 1, 1]):
            self.assertEqual(l, r)
            self.assertAlmostEqual(l, expected)
        self.assertEqual(pcm[5:], [(.5, -.5), (.25, 0), (0, .5), (0, .25), (0, 0)])
        pcm = self.render("""
            const h=2/sampleRate, d=4*h;
            const env=envelope([[0,0],[h,1],[2*h,.5],[3*h,.5],[d,0]]);
            sound! $(pcm(5*h,stereo(env,fade(s=>1,d,h,h)),2));
        """)
        envelope = [0, .5, 1, .75, .5, .5, .5, .25, 0, 0]
        fade = [0, .5, 1, 1, 1, 1, 1, .5, 0, 0]
        for (l, r), a, b in zip(pcm, envelope, fade, strict=True):
            self.assertAlmostEqual(l, a)
            self.assertAlmostEqual(r, b)

    def test_identity_sample_rate_avoids_spurious_interpolation(self):
        # n / rate * rate can differ from n. A zero after a one must remain zero.
        for rate in (44100, 48000):
            pcm = self.render("""
                const data=Array.from({length:512},(_,n)=>n%2);
                sound! $(pcm(data.length/sampleRate,sample(data)));
            """, rate)
            self.assertEqual(pcm, [(0, 0), (1, 1)] * 256)

    def test_pan_and_mix_share_explicit_start(self):
        pcm = self.render("""
            const dt=1/sampleRate, ts=[dt,2*dt,4*dt];
            const p=envelope([[0,-1],[2*dt,1]]);
            sound! $(pcm(ts[2]-ts[0],mix(pan(sample([.5,.5,.5]),p),sample([.25,.25,.25])),2)) track=3 begin=$(ts[0]);
        """)
        self.assertEqual(pcm[:2], [(0, 0), (.75, .25)])
        self.assertEqual(pcm[3], (.25, .75))
        self.assertAlmostEqual(pcm[2][0], .25 + .5 * math.sqrt(.5))
        self.assertEqual(pcm[2][0], pcm[2][1])

    def test_impulse_filter_complements_and_independent_channels(self):
        # For matching cutoff and Q, low + high = notch and notch + band = input.
        pcm = self.render("""
            const x=sample([[.5,0]]), f=envelope([[0,1000],[.002,5000]]);
            sound! $(pcm(2ms,mix(lowpass(x,f,1),highpass(x,f,1),bandpass(x,f)),2));
            sound! $(pcm(2ms,mix(notch(x,f),bandpass(x,f)),2)) begin=2ms;
        """)
        for n, (l, r) in enumerate(pcm):
            self.assertEqual(r, 0)
            self.assertAlmostEqual(l, .5 if n in (0, 96) else 0)

    def test_filter_passes_dc_and_rejects_nyquist(self):
        pcm = self.render("""
            const input=sample(Array.from({length:256},(_,n)=>[.5,n%2-.5]));
            sound! $(pcm(256/sampleRate,lowpass(input,2400),2));
        """)
        for l, r in pcm[-16:]:
            self.assertAlmostEqual(l, .5)
            self.assertAlmostEqual(r, 0)

    def test_feedback_state_is_local_to_each_event(self):
        pcm = self.render("""
            const echo=delay(sample([.5]),2/sampleRate,.5,1);
            sound! $(pcm(7/sampleRate,echo));
            sound! $(pcm(7/sampleRate,echo)) begin=$(7/sampleRate);
        """)
        self.assertEqual([x for x, _ in pcm], [0, 0, .5, 0, .25, 0, .125] * 2)

    def test_wet_reverb_has_an_audible_tail_until_event_end(self):
        pcm = self.render("sound! $(pcm(50ms,reverb(sample([[.5,0]]),.5,1),2));")
        self.assertEqual(len(pcm), 2400)
        self.assertEqual(pcm[0], (0, 0))
        self.assertGreater(max(l for l, _ in pcm), 0)
        self.assertFalse(any(r for _, r in pcm))

    def test_final_mix_clipping(self):
        src = scene("sound! $(pcm(1ms,mix(sample([.75]),sample([.5]))));")
        with self.assertRaises(VelaError) as caught:
            compile_media(src)
        self.assertEqual(caught.exception.code, "E_AUDIO_CLIP")
        self.assertEqual(samples(compile_media(src, audio=AudioOptions(clip="hard")).audio)[0], (1, 1))

    def test_shared_node_calls_effectful_input_once_even_in_svg_builds(self):
        src = scene("""
            let hits=0;
            const node=gain((s,n)=>++hits/8,.5);
            sound! $(pcm(4/sampleRate,stereo(node,node),2)) track=4;
            circle! $hits 2 3;
        """)
        for backend in BACKENDS:
            full = compile_media(src, backend=backend)
            self.assertIn(b'cx="0"', full.svg)
            self.assertEqual(samples(full.audio), [(i / 16, i / 16) for i in range(1, 5)])
            self.assertEqual(full.svg, compile_svg(src, backend=backend))
            quiet = compile_media(src, audio=AudioOptions(tracks=(1,)), backend=backend)
            self.assertEqual(quiet.svg, full.svg)
            self.assertEqual(samples(quiet.audio), [(0, 0)] * 4)

    def test_ordinary_callbacks_still_run_in_argument_order_for_each_use(self):
        pcm = self.render("""
            let count=0;
            const f=(s,n)=>++count/16;
            sound! $(pcm(2/sampleRate,stereo(f,f),2));
        """)
        self.assertEqual(pcm, [(1 / 16, 2 / 16), (3 / 16, 4 / 16)])

    def test_deep_graph_fanout_has_linear_cost(self):
        src = scene("""
            let w=sample([.5]);
            for(let i=0;i<600;i++){w=gain(mix(w,w),.5);}
            sound! $(pcm(1/sampleRate,w));
        """)
        media = compile_media(src, limits=Limits(steps=50000))
        self.assertEqual(samples(media.audio), [(.5, .5)])

    def test_pure_graph_is_skipped_but_constructors_are_checked(self):
        src = scene("sound! $(pcm(1s,pan(lowpass(white(7),900),.4),2));circle! $(2+2) 2 3;")
        vm = Compiler(src, limits=Limits(audio_samples=0))
        vm.compile(svg_only=True)
        self.assertEqual(vm.audio_sample_count, 0)
        for expr in (
            "sine()", "sine(-1)", "square(220,1)", "saw(24001)", "triangle(NaN)",
            "white(.1)", "pink(-1)", "gain(5,.1)", "fade(sine(0),0)", "mix()",
            "fade(white(),1,-.1)", "gain(white(),Infinity)", "envelope([[1,1],[1,2]])",
            "pan(white(),1.2)", "lowpass(sine(0),24000)", "notch(sine(0),1000,0)",
            "delay(white(),.2,1)", "reverb(white(),0)", "reverb(white(),1,2)",
            "sample([1,[0,0]])", "sample([],44100)", "sample([1],0)",
        ):
            with self.subTest(expr=expr), self.assertRaises(VelaError) as caught:
                compile_svg(scene(f"sound! $(pcm(1ms,{expr}));"))
            self.assertEqual(caught.exception.code, "E_TYPE")

    def test_invalid_control_reports_absolute_and_local_sample(self):
        for wave, i in (
            ("pan(white(),envelope([[0,0],[2/sampleRate,2]]))", 2),
            ("sine((s,n)=>n===2?NaN:440)", 2),
            ("gain(white(),(s,n)=>n===2?[1,1]:1)", 2),
            ("stereo((s,n)=>n===2?[0,1]:0,white())", 2),
            ("lowpass(white(),envelope([[0,-1]]),envelope([[0,-1]]))", 0),
            # Muting the output must not hide overflow in the delay or filter state.
            ("gain(delay(sample([1.7e308,1.7e308]),1/sampleRate,.9,1),0)", 1),
            ("gain(lowpass(sample([1.7e308]),sampleRate*.49),0)", 0),
        ):
            for level, numeric in product((0, 1), (False, True)):
                with self.subTest(wave=wave, level=level, numeric=numeric):
                    src = scene(f"sound! $(pcm(1ms,{wave})) track=7 begin=1ms;")
                    with self.assertRaises(VelaError) as caught:
                        compile_media(src, optimization=level, numeric=numeric)
                    err = caught.exception
                    self.assertEqual(err.code, "E_AUDIO_SAMPLE")
                    self.assertEqual(err.details["track"], 7)
                    self.assertEqual(err.details["sample_index"], i)
                    self.assertEqual(err.details["global_frame"], 48 + i)

    def test_callback_failures_keep_original_diagnostics(self):
        for callback, code in (
            ("s=>missingName", "E_NAME"),
            ("s=>{for(let i=0;i<5000;i++){} return 1;}", "E_BUDGET"),
        ):
            for backend in BACKENDS:
                with self.subTest(callback=callback, backend=backend):
                    src = scene(f"sound! $(pcm(1ms,gain({callback},.5)));")
                    with self.assertRaises(VelaError) as caught:
                        compile_media(src, backend=backend, limits=Limits(steps=2000))
                    self.assertEqual(caught.exception.code, code)
                    self.assertEqual(caught.exception.details["sample_index"], 0)

    def test_resource_limits_include_delay_storage_and_graph_work(self):
        for metric, bound, body in (
            ("allocation", 100000, "sound! $(pcm(1ms,delay(white(),2)));"),
            ("steps", 1000, "sound! $(pcm(1s,pan(lowpass(white(),3000),.5),2));"),
            ("audio_samples", 47, "sound! $(pcm(1ms,sine(220)));"),
        ):
            for level, numeric in product((0, 1), (False, True)):
                with self.subTest(metric=metric, level=level, numeric=numeric):
                    with self.assertRaises(VelaError) as caught:
                        compile_media(scene(body), limits=Limits(**{metric: bound}),
                                      optimization=level, numeric=numeric)
                    self.assertEqual(caught.exception.code, "E_BUDGET")
                    self.assertEqual(caught.exception.details["budget"]["metric"], metric)

    def test_direct_calls_and_stateful_restart(self):
        source = scene("""
            const echo=delay(sample([.5]),1/sampleRate,0,1);
            const a=echo(0), b=echo(1/sampleRate,1), c=echo(0);
            const ctrl=envelope([[0,.25],[1,.75]]);
            circle! $a $b $c;
            circle! $(ctrl(.5)) $(sine(1)(.25)) $(ctrl(0));
        """)
        svg = compile_svg(source)
        self.assertIn(b'cx="0" cy="0.5" r="0"', svg)
        self.assertIn(b'cx="0.5" cy="1" r="0.25"', svg)
        with self.assertRaises(VelaError) as caught:
            compile_svg(scene("const f=lowpass(white(),800); f(0); f(3/sampleRate);"))
        self.assertEqual(caught.exception.code, "E_TYPE")

    def test_recursive_direct_reads_preserve_outer_inputs(self):
        pcm = self.render("""
            const w=mix(sample([.125,.125,.25,.5]),
                        (s,n)=>n ? w((n-1)/sampleRate) : 0);
            sound! $(pcm(4/sampleRate,s=>w(s)));
        """)
        self.assertEqual(pcm, [(x, x) for x in (.125, .25, .5, 1)])

    def test_nested_restart_does_not_replace_outer_delay(self):
        pcm = self.render("""
            const echo=delay((s,n)=>n===1 ? .5+echo(0) : .25,1/sampleRate,0,1);
            sound! $(pcm(3/sampleRate,s=>echo(s)));
        """)
        self.assertEqual(pcm, [(0, 0), (.25, .25), (.5, .5)])

    def test_temporary_callback_waves_release_their_readers(self):
        src = scene("""
            function probe(i){ const w=delay(s=>i,.1); return w(0); }
            const live=delay(s=>.25,1/sampleRate,0,1);
            live(0);
            for(let i=0;i<12;i++){ probe(i); }
            circle! $(live(1/sampleRate)) 0 1;
        """)
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                vm = Compiler(src, backend=backend)
                self.assertIn(b'cx="0.25"', vm.compile())

    def test_direct_read_error_uses_current_call_site(self):
        src = scene("const w=sine(s=>s===0?440:-1);\nw(0);\nw(1/sampleRate);\n")
        for backend in BACKENDS:
            with self.assertRaises(VelaError) as caught:
                compile_svg(src, backend=backend)
            self.assertEqual(caught.exception.code, "E_AUDIO_SAMPLE")
            self.assertEqual(caught.exception.diagnostic(src)["snippet"], "w(1/sampleRate);")

    def test_mdct_as_signal_source(self):
        pcm = self.render("""
            const w=mdct([[48000,4,2],[1,-24,[[0,[0,2]]]]]);
            sound! $(pcm(8/sampleRate,stereo(w,gain(w,.5)),2));
        """)
        self.assertTrue(any(l for l, _ in pcm))
        for l, r in pcm:
            self.assertAlmostEqual(r, l / 2)

    def test_optimized_graph_matches_interruptible_render(self):

        source = scene("""
            const pitch=envelope([[0,110],[.05,550]]), sig=sine(pitch);
            const chord=mix(sig,saw(pitch),square(440,.4),triangle(330),pink(17),white(2));
            const dry=lowpass(fade(gain(chord,.125),.05,.003,.015),1200);
            const wet=reverb(delay(dry,.002,.3),1,.5);
            sound! $(pcm(50ms,pan(wet,.35),2));
        """)
        ref = compile_media(source, numeric=False, cancel=lambda: False)
        actual = compile_media(source, optimization=1)
        self.assertEqual(actual.manifest["audio"]["optimized_events"], 1)
        self.assertEqual(ref.audio, actual.audio)
        self.assertEqual(ref.manifest["budget_used"], actual.manifest["budget_used"])

    def test_scalar_sample_workspace_is_paid_once(self):
        # Keep the budget below the cost of even one second of ordinary
        # call frames. Compare against interpreter output at both rates.
        source = scene("""
            function decay(v,k){return s=>v*Math.exp(-k*s);}
            const f=s=>440+8*Math.sin(32*s);
            const a=gain(sine(f),decay(.25,2.1));
            const b=gain(sine(880),decay(.07,3.7));
            sound! $(pcm(1s,pan(mix(a,b),s=>s-.5),2));
            sound! $(pcm(1s,decay(.05,4))) begin=1s;
        """)
        fast = compile_media(source, limits=Limits(allocation=6*1024**2))
        self.assertEqual(fast.audio.frames, 96000)
        for rate in (44100, 48000):
            short = source.replace("1s", "10ms")
            opts = dict(audio=AudioOptions(rate))
            direct = compile_media(short, numeric=False, **opts)
            planned = compile_media(short, **opts)
            self.assertEqual(planned.audio, direct.audio)
            self.assertEqual(planned.manifest["budget_used"], direct.manifest["budget_used"])

    def test_sibling_writes_and_later_events_see_current_captures(self):
        # The pure reader appears first in the graph. A later writer must
        # invalidate the whole event's assumption of constant captures.
        values = self.render("""
            let level=.1;
            const read=s=>level, write=s=>{level+=.1;return 0;};
            sound! $(pcm(8/sampleRate,mix(read,write)));
        """)
        self.assertEqual(len(values), 8)
        for frame, value in enumerate(values):
            self.assertAlmostEqual(value[0], .1*(frame+1))
        values = self.render("""
            let level=.1;
            const w=gain(s=>1,s=>level);
            sound! $(pcm(1ms,w));
            level=.2;
            sound! $(pcm(1ms,w)) begin=1ms;
        """)
        self.assertAlmostEqual(values[0][0], .1)
        self.assertAlmostEqual(values[-1][0], .2)

    def test_fused_controls_and_wave_callbacks(self):
        src = scene("""
            const f=s=>440+8*Math.sin(32*s);
            const w=mix(sine(f),(s,n)=>.1*noise(n,7));
            sound! $(pcm(10ms,pan(gain(w,s=>.4*Math.exp(-s*3)),s=>s-.5),2));
        """)
        for backend in BACKENDS:
            for level in (0, 1):
                ref = compile_media(src, backend=backend, optimization=level, numeric=False)
                fast = compile_media(src, backend=backend, optimization=level, numeric=True)
                self.assertEqual(ref.manifest["audio"]["optimized_events"], 0)
                self.assertEqual(fast.manifest["audio"]["optimized_events"], 1)
                self.assertEqual(fast.manifest["budget_used"], ref.manifest["budget_used"])
                self.assertEqual(fast.audio.pcm, ref.audio.pcm)

    def test_late_numeric_decline_preserves_vm_sample_and_diagnostics(self):
        # The huge angle at sample 1 is evaluated by VELA's wide range reducer.
        src = scene("sound! $(pcm(1ms,lowpass((s,n)=>.1*Math.sin(n*1e9),1000)));")
        for backend in BACKENDS:
            ref = compile_media(src, backend=backend, numeric=False)
            actual = compile_media(src, backend=backend, optimization=1)
            self.assertEqual(actual.audio.pcm, ref.audio.pcm)
            self.assertEqual(actual.manifest["budget_used"], ref.manifest["budget_used"])
            with self.assertRaises(VelaError) as error:
                compile_media(scene("sound! $(pcm(1ms,gain(sine(42),(s,n)=>1/(n-7))));"),
                              backend=backend, optimization=1)
            self.assertEqual(error.exception.details["sample_index"], 7)

    def test_dense_mdct_uses_positive_sign_fft(self):

        src = scene("""
            const q=Array.from({length:512},(x,k)=>k%7-3);
            const w=mdct([[44100,512,3],[1,-60,[[0,[0,...q]]]]]);
            sound! $(pcm(25ms,w));
        """)
        from .test_mdct import inverse

        media = compile_media(src)
        spectrum = {k: .001 * q * abs(q) / 9 for k in range(512) if (q := k % 7 - 3)}
        reference = inverse(512, [(1, spectrum)])
        for n, (left, right) in enumerate(samples(media.audio)):
            t = n * 44100 / 48000
            i = int(t)
            expected = (1 - (t - i)) * reference.get(i, 0) + (t - i) * reference.get(i + 1, 0)
            self.assertEqual(left, right)
            self.assertAlmostEqual(left, expected, delta=1e-7)
