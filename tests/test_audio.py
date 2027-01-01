"""Sound declaration, sampling clocks, VM diagnostics and mixed PCM."""

import hashlib
import math
import struct
import unittest

from vela import AudioOptions, Compiler, Limits, VelaError, compile_media, compile_svg

BACKENDS = ("rust",)


def noise(n, seed=0):
    """Independent SplitMix64 oracle for deterministic indexed noise."""
    mask = (1 << 64) - 1
    x = (seed + (n + 1) * 0x9e3779b97f4a7c15) & mask
    x = (x ^ x >> 30) * 0xbf58476d1ce4e5b9 & mask
    x = (x ^ x >> 27) * 0x94d049bb133111eb & mask
    return ((x ^ x >> 31) >> 11) / 2**52 - 1


def document(body, *, imports=""):
    use = f'import {{{imports}}} from "std:audio"; ' if imports else ""
    return 'vela! 0.4; import {pcm} from "std:audio"; ' + use + "svg! {" + body + "}"


def samples(audio):
    return list(struct.iter_unpack("<ff", audio.pcm))


class AudioTests(unittest.TestCase):
    def error(self, body, code, *, imports="", **options):
        with self.assertRaises(VelaError) as raised:
            compile_media(document(body, imports=imports), **options)
        self.assertEqual(raised.exception.code, code)
        return raised.exception

    def test_configuration_and_silent_input(self):
        for config in ({"channels": 1}, {"sample_rate": 8000}, {"sample_rate": 48000.0}, {"clip": "auto"}):
            with self.subTest(**config), self.assertRaises(ValueError):
                AudioOptions(**config)
        result = compile_media(document("circle! 1 2 3;"), audio=AudioOptions(44100))
        self.assertIsNone(result.audio)
        self.assertEqual(result.manifest["audio"]["event_count"], 0)
        self.assertEqual(result.manifest["audio"]["sample_rate"], 44100)

    def test_delayed_sine_and_manifest(self):
        source = document("""
            const tone=s=>.5*Math.sin(2*Math.PI*660*s);
            sound! $(pcm(2ms,tone)) begin=-1s ...$({begin:.001});
        """)
        for backend in BACKENDS:
            result = compile_media(source, backend=backend)
            audio = result.audio
            self.assertEqual((audio.sample_rate, audio.channels, audio.frames), (48000, 2, 144))
            self.assertIsInstance(audio.pcm, bytes)
            self.assertEqual(audio.pcm[:48 * 8], bytes(48 * 8))
            for i, (left, right) in enumerate(samples(audio)[48:]):
                self.assertEqual(left, right)
                self.assertAlmostEqual(left, .5 * math.sin(math.tau * 660 * i / 48000), places=6)
            info = result.manifest["audio"]
            self.assertEqual(info["events"][0]["channels"], 1)
            self.assertEqual(info["sample_calls"], 96)
            self.assertEqual(info["pcm_bytes"], 144 * 8)
            self.assertEqual(info["pcm_sha256"], hashlib.sha256(audio.pcm).hexdigest())
            self.assertEqual(result.manifest["output_bytes"], len(result.svg))

    def test_half_frame_start_rounds_on_absolute_grid(self):
        media = compile_media(document("const at=5ms;sound! $(pcm(5ms,s=>.5,begin:at)) begin=$at;"), audio=AudioOptions(44100))
        self.assertEqual(samples(media.audio), [(0, 0)] * 221 + [(.5, .5)] * 220)

    def test_sample_rate_matches_clock_and_optimized_waveform(self):
        source = """vela! 0.4;
            import {pcm} from "std:audio";
            const duration=3/sampleRate;
            svg! data-hz=$sampleRate {
                sound! $(pcm(duration,(s,i)=>[s,i/sampleRate],2)) track=1;
            }"""
        for backend in BACKENDS:
            for rate in (48000, 44100):
                for level in (0, 1, 2):
                    with self.subTest(backend=backend, rate=rate, level=level):
                        media = compile_media(source, backend=backend, optimization=level,
                                              audio=AudioOptions(rate, tracks=(1,)))
                        self.assertIn(f'data-hz="{rate}"'.encode(), media.svg)
                        expected = b"".join(struct.pack("<ff", i / rate, i / rate) for i in range(3))
                        self.assertEqual(media.audio.pcm, expected)
                        self.assertEqual(media.manifest["audio"]["optimized_events"], 1)

    def test_sample_rate_is_read_only_and_can_be_shadowed(self):
        for backend in BACKENDS:
            self.error("sampleRate=44100;", "E_TYPE", backend=backend)
            self.assertIn(b'x="48000"', compile_svg("vela! 0.4;svg! x=$sampleRate;", backend=backend))
            source = "vela! 0.4; const sampleRate=12; svg! x=$sampleRate;"
            self.assertIn(b'x="12"', compile_svg(source, backend=backend))

    def test_track_selection_preserves_timeline_and_stereo(self):
        source = document("""
            const voice=2;
            sound! $(pcm(.125ms,s=>.25));
            sound! $(pcm(.125ms,s=>[.5,-.5],2)) track=$voice begin=.125ms;
            sound! $(pcm(.125ms,s=>.125)) track=2 begin=.125ms;
            sound! $(pcm(.125ms,s=>.25)) track=0 ...$({begin:.00025});
        """)
        steps = []
        mix = compile_media(source, on_step=lambda e, _: steps.append(e))
        self.assertEqual([e["track"] for e in steps if e["kind"] == "sound"], [0, 2, 2, 0])
        quiet, tone, speech = [(0, 0)] * 6, [(.25, .25)] * 6, [(.625, -.375)] * 6
        self.assertEqual(samples(mix.audio), tone + speech + tone)
        for tracks, expected in (
            ((0,), tone + quiet + tone), ((2, 2), quiet + speech + quiet),
            ((2, 0), tone + speech + tone), ((255,), quiet * 3),
        ):
            with self.subTest(tracks=tracks):
                media = compile_media(source, audio=AudioOptions(tracks=tracks), optimization=1)
                self.assertEqual(media.svg, mix.svg)
                self.assertEqual(samples(media.audio), expected)
                info = media.manifest["audio"]
                self.assertEqual(info["tracks"], [0, 2])
                self.assertEqual(info["selected_tracks"], sorted(set(tracks)))
                self.assertEqual([e["track"] for e in info["events"]], [0, 2, 2, 0])

    def test_track_argument_order_and_isolated_callback_side_effects(self):
        source = document("""
            let i=0;
            const firstTrack=i++;
            sound! $(pcm(i++===1?.000125:0,(s,n)=>++i)) track=$firstTrack;
            sound! $(pcm(.125ms,s=>i/16)) track=$(i===2?255:0);
            text! { characters! $i; }
        """)
        for backend in BACKENDS:
            result = compile_media(source, backend=backend, audio=AudioOptions(tracks=(255,)))
            self.assertIn(b">2</text>", result.svg)
            self.assertEqual(samples(result.audio), [(.125, .125)] * 6)
            self.assertEqual(result.manifest["audio"]["sample_calls"], 12)
        err = self.error("sound! $(pcm(1ms,s=>1/0)) track=7;", "E_AUDIO_SAMPLE", audio=AudioOptions(tracks=(0,)))
        self.assertEqual(err.details["track"], 7)

    def test_track_errors(self):
        for track in ("-1", "256", ".5", "1ms", "voice", "$(false)", "$(1/0)", "$([2])"):
            with self.subTest(track=track):
                err = self.error(f"sound! $(pcm(1ms,s=>0)) track={track};", "E_SOUND_SYNTAX")
                self.assertEqual(err.details["parameter"], "track")
        self.error("sound! 1 2 3 $(pcm(1ms,s=>0));", "E_SOUND_SYNTAX")
        self.error("sound! $(pcm(1ms,s=>0)) track=0 track=1;", "E_DUP_ATTR")
        for tracks in ((-1,), (256,), (False,), (2.0,), ("1",), 1):
            with self.subTest(tracks=tracks), self.assertRaises(ValueError):
                AudioOptions(tracks=tracks)

    def test_clip_uses_only_selected_tracks(self):
        body = """
            sound! $(pcm(.125ms,s=>.75)) track=4 begin=100ms;
            sound! $(pcm(.125ms,s=>.5)) track=1 begin=100ms;
            sound! $(pcm(.125ms,s=>-.5)) track=5 begin=100ms;
        """
        self.assertEqual(compile_media(document(body)).manifest["audio"]["peak"], .75)
        err = self.error(body, "E_AUDIO_CLIP", audio=AudioOptions(tracks=(1, 4)))
        self.assertEqual(err.details["track"], 1)
        self.assertEqual(err.details["related_events"], [0, 1])
        self.assertEqual(err.details["global_frame"], 4800)

    def test_field_order_and_snapshot_at_declaration(self):
        source = document("""
            let i=0;
            const f=s=>i/8;
            sound! $(pcm((i++)*0+.000125,i++===1?f:null)) begin=$((++i)/1000);
            i=4;
            sound! $(pcm(.125ms,f));
            text! { characters! $i; }
        """)
        result = compile_media(source)
        self.assertIn(b">4</text>", result.svg)
        self.assertEqual(samples(result.audio), [(.5, .5)] * 6 + [(0, 0)] * 138 + [(.375, .375)] * 6)

    def test_mutable_stereo_and_callback_state_are_private(self):
        source = document("""
            const a=[0,0];
            let calls=0;
            sound! $(pcm(.125ms,(s,n)=>{
                a[0]=n/8;
                a[1]=++calls/8;
                return a;
            },2));
            text! { characters! $calls; }
        """)
        for backend in BACKENDS:
            result = compile_media(source, backend=backend)
            self.assertEqual(samples(result.audio), [(n / 8, (n + 1) / 8) for n in range(6)])
            self.assertIn(b">0</text>", result.svg)
            self.assertEqual(compile_svg(source, backend=backend), result.svg)

    def test_explicit_starts_and_local_audio_time(self):
        source = document("""
            const tick=s=>.125;
            g! transform=$(translate(.125,0)) {
                sound! $(pcm(.125ms,(s,n)=>(getCTM()*[0,0])[0])) begin=2ms;
            }
            sound! $(pcm(.125ms,tick)) begin=1ms;
            sound! $(pcm(.125ms,tick));
            sound! $(pcm(.125ms,tick)) begin=2ms;
            sound! $(pcm(.125ms,tick)) begin=0;
        """)
        steps = []
        media = compile_media(source, on_step=lambda e, _: steps.append(e))
        events = [e for e in steps if e["kind"] == "sound"]
        self.assertEqual([e["start_frame"] for e in events], [96, 48, 0, 96, 0])
        self.assertEqual([e["frames"] for e in events], [6] * 5)
        self.assertEqual(media.audio.frames, 102)
        self.assertEqual(samples(media.audio)[-6:], [(.25, .25)] * 6)

    def test_timing_errors(self):
        for duration in ("0", "-1s", ".001ms", '"1min"', "Infinity", "(1/0)", "false", "[1]" ):
            with self.subTest(duration=duration):
                err = self.error(f"sound! $(pcm({duration},s=>0));", "E_AUDIO_TIME")
                self.assertEqual(err.details["sample_rate"], 48000)
        self.error("sound! $(pcm(.1ms,s=>0)) begin=-1;", "E_AUDIO_TIME")

    def test_signature_and_channel_errors(self):
        self.error("sound! 1ms;", "E_AUDIO_SOURCE")
        for fields in ("", "$(pcm(1ms,s=>0)) 0", "$(pcm(1ms,s=>0)) end=1s",
                       "$(pcm(1ms,s=>0)) begin=0 ...$({end:1})"):
            with self.subTest(fields=fields):
                self.error(f"sound! {fields};", "E_SOUND_SYNTAX")
        self.error("sound! $(pcm(1ms,42));", "E_TYPE")
        for bad in ("null", "true", "1e40", "0/0", "'0'", "[]", "[0]", "[1,2,3]", "[0,0]"):
            with self.subTest(value=bad):
                err = self.error(f"sound! $(pcm(.1ms,(s,n)=>n===2?{bad}:0));", "E_AUDIO_SAMPLE")
                self.assertEqual(err.details["sample_index"], 2)

    def test_sample_diagnostics_preserve_context(self):
        body = """
            macro hit(){ sound! $(pcm(.1ms,(s,n)=>[0,n===3?1/0:0],2)) begin=1ms; }
            sound! $(pcm(.1ms,s=>0));
            hit();
        """
        for backend in BACKENDS:
            err = self.error(body, "E_AUDIO_SAMPLE", backend=backend)
            info = err.diagnostic(document(body))
            self.assertEqual(info["node"]["name"], "sound!")
            self.assertEqual([call["name"] for call in info["calls"]], ["hit", "pcm.read"])
            self.assertEqual(info["event_index"], 1)
            self.assertEqual(info["sample_time"], 3 / 48000)
            self.assertEqual((info["sample_index"], info["global_frame"], info["channel"]), (3, 51, 1))
            err = self.error("sound! $(pcm(.1ms,(s,n)=>n===2?missing:0));", "E_NAME", backend=backend)
            self.assertEqual(err.details["sample_index"], 2)

    def test_clip_after_cancellation_and_before_float32_rounding(self):
        result = compile_media(document("""
            sound! $(pcm(.125ms,s=>2));
            sound! $(pcm(.125ms,s=>[.5,-.5],2));
            sound! $(pcm(.125ms,s=>-2));
        """))
        self.assertEqual(samples(result.audio), [(.5, -.5)] * 6)
        err = self.error("""
            sound! $(pcm(.125ms,s=>[0,1],2));
            macro high(){ sound! $(pcm(.125ms,(s,n)=>[0,n===3?2**-26:0],2)); }
            high();
        """, "E_AUDIO_CLIP")
        self.assertEqual(err.stack[-1][0], "high")
        self.assertEqual(err.details["peak"], 1 + 2**-26)
        self.assertEqual(err.details["related_events"], [0, 1])
        self.assertEqual((err.details["global_frame"], err.details["channel"]), (3, 1))

    def test_hard_clip_counts_frames_across_blocks(self):
        source = document("sound! $(pcm(.125ms,(s,n)=>[n/2,-n],2)) begin=$(4094/48000);")
        media = compile_media(source, audio=AudioOptions(clip="hard"))
        self.assertEqual(media.manifest["audio"]["clipped_frames"], 4)
        self.assertEqual(media.manifest["audio"]["peak"], 5)
        self.assertEqual(samples(media.audio)[-6:], [(0, 0), (.5, -1)] + [(1, -1)] * 4)
        err = self.error("sound! $(pcm(.125ms,(s,n)=>[n/2,-n],2)) begin=$(4094/48000);", "E_AUDIO_CLIP")
        self.assertEqual(err.details["global_frame"], 4099)

    def test_sparse_blocks_mix_in_commit_order_not_start_time_order(self):
        # Sorting by start time or grouping by track would add .25 to a large
        # value before cancellation and lose the signal to binary64 rounding.
        media = compile_media(document("""
            sound! $(pcm(.125ms,(s,n)=>n===0?2**60:0)) begin=$(8194/48000);
            sound! $(pcm(.125ms,(s,n)=>n===2?-(2**60):0)) track=1 begin=$(8192/48000);
            sound! $(pcm(.125ms,(s,n)=>n===1?.25:0)) begin=$(8193/48000);
        """))
        self.assertEqual(media.audio.pcm, bytes(8194 * 8) + struct.pack("<ff", .25, .25) + bytes(5 * 8))

    def test_indexed_noise_is_independent_of_random_state(self):
        self.assertEqual(noise(0), 0.7666216164272852)
        self.assertEqual(noise(1), -0.13694400590298006)
        self.assertEqual(noise(0, 42), 0.4831297575436466)
        self.assertEqual(noise(2**53 - 1, 2**53 - 1), 0.14304712516921092)
        for backend in BACKENDS:
            result = compile_media(document("""
                seed! 42;
                sound! $(pcm(.125ms,(s,n)=>[noise(n,42),2*Math.random()-1],2));
            """, imports="noise"), backend=backend)
            self.assertEqual(result.manifest["random_calls"], 0)
            self.assertEqual(result.manifest["random_position"], 0)
            expected = b"".join(struct.pack("<ff", noise(i, 42), noise(i, 42 + 0xd1b54a32d192ed03))
                                for i in range(6))
            self.assertEqual(result.audio.pcm, expected)
        for args in ("", "1,2,3", "1.2", "-1", "1,-1", "false", "0,2**53", "0/0"):
            with self.subTest(args=args):
                self.error(f"noise({args});", "E_TYPE", imports="noise")

    def test_audio_budgets_cover_overlaps_and_sparse_events(self):
        for body, metric, limit in (
            ("sound! $(pcm(1ms,s=>0));", "audio_events", 0),
            ("sound! $(pcm(1ms,s=>0));sound! $(pcm(1ms,s=>0));", "audio_samples", 95),
            ("sound! $(pcm(1ms,s=>0)) begin=1ms;", "audio_frames", 95),
            ("sound! $(pcm(1ms,s=>0)) begin=1e308;", "audio_frames", 1000),
            ("sound! $(pcm(.125ms,s=>0)) begin=1s;", "allocation", 10000),
        ):
            with self.subTest(metric=metric):
                err = self.error(body, "E_BUDGET", limits=Limits(**{metric: limit}))
                self.assertEqual(err.details["budget"]["metric"], metric)

    def test_cancelled_sampling_never_commits_partial_event(self):
        for backend in BACKENDS:
            vm = Compiler(document("sound! $(pcm(1ms,s=>s));"), backend=backend)
            checks = iter(range(100))
            vm.cancel = lambda: next(checks) == 50
            with self.assertRaises(VelaError) as error:
                vm.compile()
            self.assertEqual(error.exception.code, "E_BUDGET")
            self.assertIn("sample_index", error.exception.details)
            self.assertEqual(vm.audio_events, [])

    def test_sound_only_macros_commit_on_continue_break_and_return(self):
        source = document("""
            macro hit(i){ sound! $(pcm(.125ms,s=>(i+1)/8)) begin=$(i*.000125); }
            macro sequence(){
                for(const i of [0,1,2,3]){
                    hit(i);
                    if(i===0){ continue; }
                    if(i===1){ break; }
                }
                for(let i=2;i<5;i++){
                    hit(i);
                    return;
                }
                hit(4);
            }
            sequence();
        """)
        for backend in BACKENDS:
            media = compile_media(source, backend=backend)
            self.assertEqual(media.svg, compile_svg(document("")))
            self.assertEqual(samples(media.audio), [(x, x) for x in (.125, .25, .375) for _ in range(6)])
            events = media.manifest["audio"]["events"]
            self.assertEqual([e["start_frame"] for e in events], [0, 6, 12])
            self.assertEqual([call["name"] for call in events[-1]["calls"]], ["sequence", "hit"])

    def test_failed_macro_or_iteration_discards_only_pending_events(self):
        for backend in BACKENDS:
            for body in (
                """
                macro fail(){ sound! $(pcm(.125ms,s=>.5)); missing(); }
                sound! $(pcm(.125ms,s=>.25));
                fail();
                """,
                """
                for(const i of [1,2]){
                    sound! $(pcm(.125ms,s=>i/4));
                    if(i===2){ missing(); }
                }
                """,
            ):
                with self.subTest(backend=backend, body=body):
                    vm = Compiler(document(body), backend=backend)
                    with self.assertRaises(VelaError) as error:
                        vm.compile()
                    self.assertEqual(error.exception.code, "E_NAME")
                    self.assertEqual(len(vm.audio_events), 1)
                    self.assertEqual(vm.audio_events[0].pcm[0], .25)
                    self.assertEqual(vm.audio_sample_count, 12)
                    self.assertIsNone(vm.audio)

    def test_untaken_branches_do_not_fire_or_call_wave(self):
        source = document("""
            if(false){ sound! $(pcm(1s,s=>missing())); }
            let calls=0;
            sound! $(pcm(.125ms,(s,n)=>n%2===0 ? ++calls/8 : 0));
            text! { characters! $calls; }
        """)
        for backend in BACKENDS:
            media = compile_media(source, backend=backend, optimization=1)
            self.assertEqual(media.manifest["audio"]["event_count"], 1)
            self.assertIn(b">0</text>", media.svg)
            self.assertEqual(samples(media.audio)[::2], [(x, x) for x in (.125, .25, .375)])
