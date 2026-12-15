"""Visual builds preserve sound headers and observable callback effects."""

import unittest
from unittest.mock import patch

from vela import Compiler, Limits, VelaError, compile_media, compile_svg

from .test_audio import BACKENDS, document


class VisualBuildTests(unittest.TestCase):
    def test_pure_and_private_state_avoid_sampling(self):
        source = document("""
            let s1=0, s2=0;
            const {sin}=Math;
            function wave(t){ s1=.9*s1+sin(t); return s1/10; }
            const other=t=>s2+=t;
            function scale(t){ return Math.min(1,t); }
            macro note(i){ !sound 2 10s $((s,n)=>.2*scale(s)*noise(n,i)); }
            !sound 1 10s $wave;
            !sound 10s $other;
            for(const i of [1,2]){ note(i); }
            circle 2 2 1;
            const tail=[];
            !timeline begin=1s { !sound 2s $(s=>tail.push(s)); }
        """, imports="noise")
        for level in range(3):
            for backend in BACKENDS:
                with (
                    self.subTest(level=level, backend=backend),
                    patch("vela.audio.dispatch._sample") as sample,
                    patch("vela.compiler.mix_audio") as mix,
                ):
                    vm = Compiler(
                        source,
                        optimization=level,
                        backend=backend,
                        limits=Limits(audio_samples=0, allocation=50000),
                    )
                    out = vm.compile(svg_only=True)
                    self.assertIn(b"<circle", out)
                    sample.assert_not_called()
                    mix.assert_not_called()
                    self.assertIsNone(vm.audio)
                    info = vm.manifest(out)["audio"]
                    self.assertEqual(info["tracks"], [0, 1, 2])
                    self.assertEqual(info["event_count"], 5)
                    self.assertEqual(info["skipped_events"], 5)
                    self.assertEqual(info["events"][-1]["start_frame"], 48000)
                    call = info["events"][2]["calls"][0]
                    self.assertEqual((call["name"], call["file"]), ("note", "main.vela"))
                    self.assertEqual(vm.audio_sample_count, 0)
                    self.assertTrue(all(e.pcm is None for e in vm.audio_events))

    def test_shared_state_random_and_aliases_match_full_build(self):
        cases = [
            "let x=0; !sound 1ms $(s=>++x/100); circle $x 0 1;",
            "const a=[0], b=a; !sound 1ms $(s=>++a[0]/100); circle $(b[0]) 0 1;",
            "let n=0; const step=s=>++n/100; !sound 1ms $(s=>step(s)); circle $n 0 1;",
            "const a=[]; !sound 1ms $(s=>a.push(s)/100); circle $(a.length) 0 1;",
            "!sound 1ms $(s=>Math.random()); circle $(Math.random()) 0 1;",
            "const r=Math.random; !sound 1ms $r; circle $(r()) 0 1;",
            "!sound 1ms $(s=>{!seed 17;return 0;}); circle $(Math.random()) 0 1;",
            "let k=0; const f=s=>++k/100; !sound 1ms $f; circle $(f(0)) 0 1;",
            "let k=0; function w(s){return ++k/100;} const a=w; !sound 1ms $w; circle $(a(0)) 0 1;",
            "let n=0; function w(s){return ++n/100;} macro m(){ !sound 1ms $w; } m(); circle $n 0 1;",
            "let x=0; for(const i of [0,1]){ circle $x 0 1; !sound 1ms $(s=>++x/200); }",
            "let k=0; !sound 1ms $(s=>++k/100); !sound 1ms $(s=>0) begin=$(k/1000); circle $k 0 1;",
            "let x=0; !sound 1ms $((s,n,t=++x)=>{let x=0;return t/100;}); circle $x 0 1;",
            "let k=0; const foo=s=>0; !sound 1ms $(s=>{const foo=t=>++k/100;return foo(s);}); circle $k 0 1;",
            "const it=[1,2].values(); !sound 1ms $(s=>{const a=[...it];return 0;}); circle $(it.next().done?1:0) 0 1;",
            "let x=0; const f=s=>++x/100; !sound 1ms $(s=>[f][0](s)); circle $x 0 1;",
        ]
        for backend in BACKENDS:
            for level in (0, 1):
                for case in cases:
                    with self.subTest(case=case, backend=backend, level=level):
                        opts = {"seed": 12, "backend": backend, "optimization": level}
                        src = document(case)
                        self.assertEqual(compile_svg(src, **opts), compile_media(src, **opts).svg)

    def test_mixed_dependencies_keep_only_required_calls(self):
        source = document("""
            let k=0;
            !sound 10s $(s=>s);
            !sound 1ms $(s=>++k/100);
            !sound 2 1ms $(s=>0) begin=$(k/1000);
            circle $k 0 1;
        """)
        for backend in BACKENDS:
            vm = Compiler(source, backend=backend, limits=Limits(audio_samples=48))
            out = vm.compile(svg_only=True)
            info = vm.manifest(out)["audio"]
            self.assertIn(b'cx="48"', out)
            self.assertEqual(info["skipped_events"], 2)
            self.assertEqual(info["sample_calls"], 48)
            self.assertEqual(info["events"][-1]["start_frame"], 2304)
            self.assertEqual(info["pcm_bytes"], 0)

    def test_private_tail_with_literal_graphics_and_unknown_calls(self):
        src = document("""
            const history=[];
            !sound 1s $(s=>history.push(s));
            circle 1 2 3;
        """)
        self.assertIn(b"<circle", compile_svg(src, limits=Limits(audio_samples=0)))

    def test_evaluate_headers_once_and_keep_diagnostics(self):
        src = document("""
            let k=0;
            !sound $(k++) $(k++===1?.001:0) $((++k===3)?s=>NaN:null) begin=$((++k)/1000);
            text { !text $k; }
        """)
        vm = Compiler(src)
        svg = vm.compile(svg_only=True)
        self.assertIn(b">4</text>", svg)
        self.assertEqual(vm.audio_events[0].start, 192)
        self.assertEqual(vm.audio_sample_count, 0)
        for header, code in (
            ("256 1ms $(t=>0)", "E_SOUND_SYNTAX"),
            ("0 $(t=>0)", "E_AUDIO_TIME"),
            ("1ms $(false)", "E_AUDIO_SAMPLE"),
            ("1ms $(t=>0) begin=-1", "E_AUDIO_TIME"),
        ):
            with self.subTest(header=header), self.assertRaises(VelaError) as exc:
                compile_svg(document(f"!sound {header};"))
            self.assertEqual(exc.exception.code, code)
        for limits in (Limits(audio_frames=47), Limits(audio_events=0)):
            with self.assertRaises(VelaError):
                compile_svg(document("!sound 1ms $(s=>0);"), limits=limits)

    def test_full_diagnostics_and_observers(self):
        for value, code in (("NaN", "E_AUDIO_SAMPLE"), ("2", "E_AUDIO_CLIP")):
            src = document(f"!sound 1ms $(s=>{value});")
            self.assertEqual(compile_svg(src), compile_svg(document("")))
            with self.assertRaises(VelaError) as exc:
                compile_media(src)
            self.assertEqual(exc.exception.code, code)
        steps = []
        compile_svg(document("!sound 1ms $(s=>0);"), on_step=lambda e, _: steps.append(e))
        self.assertEqual([s["status"] for s in steps if s["kind"] == "sound"], ["sampled"])
