"""Differential tests against the unoptimized audio VM with and without numeric plans."""

import unittest

from vela import Compiler, Limits, VelaError

from .test_audio import BACKENDS, document


class AudioKernelTests(unittest.TestCase):
    def compare(self, body, optimized, hits=0, *, imports=""):
        src = document(body, imports=imports)
        reference = None
        for backend in BACKENDS:
            for level, numeric in ((0, False), (0, True), (1, True), (2, True)):
                vm = Compiler(src, seed=42, backend=backend, optimization=level, numeric=numeric)
                svg = vm.compile()
                events = [(e.start, e.channels, e.pcm.tobytes()) for e in vm.audio_events]
                data = svg, events, vm.audio, vm.steps, vm.allocated, vm.random_calls
                if reference is None:
                    reference = data
                self.assertEqual(data, reference, (backend, level))
                self.assertEqual(vm.audio_stats["optimized_events"], optimized if numeric else 0)
                self.assertEqual(vm.audio_stats["cache_hits"], hits if numeric else 0)
        return vm.audio_events

    def test_stereo_with_helpers_and_destructured_math(self):
        self.compare("""
            const {sin, PI, exp, min}=Math;
            const env=s=>min(1,s/.001)*exp(-25*s);
            function tone(s,f){return .1*env(s)*sin(2*PI*f*s);}
            for (const i of [1,2,1]){
                sound! $(pcm(3ms,(s,n)=>{
                    const a=tone(s,330), b=.03*noise(n,i);
                    return [a+b,.05*Math.cos(n%9)-b];
                },2)) begin=$(i*.01);
            }
        """, 3, 1, imports="noise")

    def test_cache_uses_current_transitive_captures_and_length(self):
        events = self.compare("""
            let gain=.1;
            const level=x=>gain*x, wave=s=>level(.5);
            sound! $(pcm(1ms,wave));
            gain=.2;
            sound! $(pcm(1ms,wave));
            sound! $(pcm(2ms,wave));
            gain=.1;
            sound! $(pcm(1ms,wave)) begin=.1;
        """, 4, 1)
        self.assertEqual(events[0].pcm, events[3].pcm)
        self.assertNotEqual(events[0].pcm, events[1].pcm)

    def test_signed_zero_in_both_caches(self):
        events = self.compare("""
            let zero=0;
            const wave=()=>Math.sin(zero);
            sound! $(pcm(1ms,wave));
            zero=-0;
            sound! $(pcm(1ms,wave));
        """, 2)
        self.assertNotEqual(events[0].pcm.tobytes(), events[1].pcm.tobytes())

    def test_fallback_counts_nested_calls_once(self):
        # Unequal branch costs keep the warm-up event on the VM, so half()
        # warms up independently. The second event falls back on a string.
        source = """vela! 0.4; import {pcm} from "std:audio"; svg! {
            const half=x=>x*.5, a=[.1,".2"];
            sound! $(pcm(WARM/sampleRate,(s,i)=>half(i%2 ? .1 : i*0)));
            let hits=0;
            sound! $(pcm(2/sampleRate,(s,i)=>{ hits+=1; return half(a[i]); }));
            circle! $hits 0 1;
        }"""

        def render(src, backend, level, numeric):
            vm = Compiler(src, backend=backend, optimization=level, seed=42, numeric=numeric)
            svg = vm.compile()
            report = vm.manifest(svg)
            self.assertEqual(report["audio"]["optimized_events"], 0)
            return report["budget_used"], svg, vm.audio.pcm

        for backend in BACKENDS:
            for level in (1, 2):
                # Exercise a helper entering, starting and reusing its plan.
                for warm in (4, 5, 6):
                    with self.subTest(backend=backend, level=level, warm=warm):
                        src = source.replace("WARM", str(warm))
                        direct = render(src, backend, level, False)
                        self.assertEqual(render(src, backend, level, True), direct)

    def test_equal_cost_numeric_branches_use_sample_plan(self):
        self.compare("""
            const half=x=>x*.5;
            sound! $(pcm(1ms,s=>s?1e-4:0));
            sound! $(pcm(1ms,(s,i)=>half(i%2 ? .1 : 0)));
        """, 2)

    def test_dynamic_dispatch_and_side_effects_use_reference_path(self):
        self.compare("""
            let i=0;
            const {random}=Math;
            const data=[.1];
            const tick=()=>i++;
            const f=x=>tick()*.0001;
            sound! $(pcm(1ms,f));
            sound! $(pcm(1ms,s=>.1*random()));
            sound! $(pcm(1ms,s=>{data[0]=s;return data[0];}));
            sound! $(pcm(1ms,s=>s?tick()*.0001:0));
            g! {const Math={sin:tick}; sound! $(pcm(1ms,s=>Math.sin(s)*.0001));}
            circle! $i 4 2;
        """, 0)

    def test_bound_helper_inlining(self):
        declarations = 'const f0=s=>s;'
        for n in range(1, 9):
            declarations += f'const f{n}=s=>f{n-1}(s)+f{n-1}(s);'
        self.compare(declarations + 'sound! $(pcm(.025ms,f8));', 0)

    def compare_error(self, body, limits=None, cancel_at=None, *, imports=""):
        src = document(body, imports=imports)
        reference = None
        for backend in BACKENDS:
            for level in (0, 1):
                checks = 0

                def cancel():
                    nonlocal checks
                    checks += 1
                    return checks == cancel_at

                vm = Compiler(
                    src, limits=limits, backend=backend, optimization=level, numeric=bool(level),
                    cancel=cancel if cancel_at else None,
                )
                with self.assertRaises(VelaError) as raised:
                    vm.compile()
                error = raised.exception.diagnostic(src)
                data = error, vm.steps, vm.allocated, checks
                if reference is None:
                    reference = data
                self.assertEqual(data, reference, (backend, level))
        return error

    def test_late_errors_keep_exact_frame_and_accounting(self):
        for wave, index in [("n/(n-7)", 7), ("[0,n*1e38]", 4), ("noise(n,2-n)", 3)]:
            with self.subTest(wave=wave):
                error = self.compare_error(f'sound! $(pcm(1ms,(s,n)=>{wave})) begin=.01;', imports="noise")
                self.assertEqual(error["sample_index"], index)
                self.assertEqual(error["global_frame"], 480 + index)

    def test_preflight_and_cache_hit_never_skip_limits_or_cancel(self):
        body = 'const f=s=>.1*Math.sin(440*s);sound! $(pcm(1ms,f));sound! $(pcm(1ms,f)) begin=.1;'
        # Scalar call frames are now reused. A stereo result still allocates
        # a fresh array on every frame, including when replay is declined.
        stereo = body.replace(".1*Math.sin(440*s)", "[.1*Math.sin(440*s),0]").replace("pcm(1ms,f)", "pcm(1ms,f,2)")
        # The protocol object is allocated before the first sample of event 1.
        setup = self.compare_error(stereo, Limits(allocation=28000))
        self.assertEqual(setup["event_index"], 1)
        self.assertEqual(setup["budget"]["metric"], "allocation")
        self.assertEqual(setup["budget"]["limit"], 28000)
        self.assertGreater(setup["budget"]["used"], 28000)
        for src, limits in ((body, Limits(steps=1100)), (stereo, Limits(allocation=30000))):
            error = self.compare_error(src, limits)
            self.assertEqual(error["event_index"], 1)
            self.assertGreater(error["sample_index"], 0)
        self.compare_error(body, Limits(depth=1))
        self.compare_error(body, cancel_at=100)
        self.compare_error('sound! $(pcm(1ms,s=>[s,s],2));', Limits(array=1))
        self.compare_error('function f(x){return f(x);} sound! $(pcm(1ms,f));', Limits(depth=5))
        self.compare_error('const x=.1; sound! $(pcm(1ms,s=>{const y=x,x=0;return y;}));')
