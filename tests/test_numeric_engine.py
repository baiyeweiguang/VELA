"""Compare numeric specialization with ordinary calls, including VM costs."""

import unittest

from vela import Compiler, Limits, VelaError

from .test_audio import BACKENDS, document


class NumericEngineTests(unittest.TestCase):
    def compare(self, body, *, accelerated=True, limits=None, error=None, imports=""):
        src = document(body, imports=imports)
        reference = None
        for backend in BACKENDS:
            for level, numeric in ((0, False), (0, True), (1, True), (2, True)):
                with self.subTest(backend=backend, level=level, numeric=numeric):
                    vm = Compiler(src, backend=backend, optimization=level, numeric=numeric,
                                  seed=42, limits=limits)
                    if error:
                        with self.assertRaises(VelaError) as raised:
                            vm.compile()
                        self.assertEqual(raised.exception.code, error)
                        result = raised.exception.diagnostic(src)
                    else:
                        result = vm.compile()
                    events = [e.pcm.tobytes() for e in vm.audio_events]
                    data = result, events, vm.audio, vm.steps, vm.allocated, vm.random_calls
                    if reference is None:
                        reference = data
                    self.assertEqual(data, reference)
                    # Older native extensions lack the ordinary call hook.
                    if not error and (backend == "python" or events
                                      or vm.vm["capabilities"]["numeric_call"]):
                        self.assertEqual(vm.numeric_stats["calls"] > 0, numeric and accelerated)
        return reference[0]

    def test_counted_loop_with_indexed_coefficients(self):
        self.compare("""
            const a=[.1,.044,.012,.009];
            !sound 1ms $(s=>{
                const w=1382*s;
                let y=0;
                for(let k=0;k<4;k++){y+=a[k]*Math.sin((k+1)*w);}
                return y;
            });
        """)

    def test_dynamic_table_observes_edits_between_events(self):
        self.compare("""
            const a=[.1,.2,.3], wave=(s,n)=>a[n%3];
            !sound 1ms $wave;
            a[1]=-.2;
            !sound 1ms $wave begin=1ms;
        """)

    def test_repeated_expressions_and_table_rows(self):
        self.compare("""
            const rows=[[.12,.31],[.08,.42]];
            const wave=(s,i)=>{
                const x=rows[i%2][0];
                return [x*Math.sin(s*100),rows[i%2][1]*Math.sin(s*100)];
            };
            !sound 1ms $wave;
            rows[0]=[.2,.1];
            !sound 1ms $wave begin=1ms;
        """)
        self.compare("""
            const rows=[[.1],[.2],[]];
            !sound 1ms $((s,n)=>rows[n%3][0]);
        """, error="E_AUDIO_SAMPLE")

    def test_ordinary_defaults_state_and_mutable_array(self):
        self.compare("""
            let y=0;
            const a=[1,2];
            function f(i,k=2){y+=k*a[i%2];return y;}
            for(let i=0;i<24;i++){f(i);}
            a[0]=5; y=3;
            for(let i=0;i<24;i++){f(i);}
            circle $(f(0,4)) $y 1;
        """)

    def test_captured_bound_changes_within_the_loop(self):
        self.compare("""
            let n=1;
            !sound 1ms $(s=>{
                n=4;
                let x=0;
                for(let k=0;k<n;k++){n-=1; x+=.1;}
                return x;
            });
        """, accelerated=False)

    def test_recurrence_preserves_assignment_order_and_final_state(self):
        self.compare("""
            let p=.02,q=.01;
            const wave=(s,n)=>{
                const y=.75*p-.65*q+.03*noise(n,1);
                q=p; p=y;
                return [p,q];
            };
            !sound 1ms $wave;
            !sound 1ms $wave begin=1ms;
            text { !text $(p+","+q); }
        """, imports="noise")

    def test_table_coercion_does_not_double_apply_state(self):
        self.compare("""
            let count=0;
            const a=[.01,.04,.06,.03,".05"];
            !sound 1ms $((s,n)=>{count+=1;return a[n%5]*2;});
            circle $count 1 2;
        """, accelerated=False)
        # A non-numeric first element cannot supply the per-call cost.
        table = 'const a=[".3",.1,.2];'
        self.compare(table + '!sound .0625ms $((s,n)=>a[n]*2);', accelerated=False)
        self.compare(table + '!sound .0625ms $((s,n)=>a[n]);', error="E_AUDIO_SAMPLE")

    def test_recurrence_failure_and_budget_restore_probe(self):
        body = "let x=0; !sound 1ms $(s=>{x+=1;return 1/(x-9);}) begin=1ms;"
        diagnostic = self.compare(body, error="E_AUDIO_SAMPLE")
        self.assertEqual(diagnostic["sample_index"], 8)
        self.compare(body, limits=Limits(steps=100), error="E_BUDGET")

    def test_ordinary_call_guards_argument_types(self):
        self.compare("""
            function f(x){return x+1;}
            let sum=0;
            for(let i=0;i<32;i++){sum+=f(i);}
            text { !text $(f("v")+sum); }
        """)

    @unittest.skipUnless("cpp" in BACKENDS, "optional computation VM")
    def test_native_capabilities_match_ordinary_call_dispatch(self):
        import _vela_nativevm

        src = """!vela 0.4; svg {
            const f=x=>x*2;
            for(let i=0;i<12;i++){f(i);}
        }"""
        vm = Compiler(src, backend="cpp", optimization=1)
        report = vm.manifest(vm.compile())
        info = report["vm"]
        self.assertEqual(info["version"], _vela_nativevm.__version__)
        self.assertEqual(info["capabilities"], {
            "numeric_call": report["numeric"]["calls"] > 0,
            "sincos": callable(getattr(_vela_nativevm, "sincos", None)),
            "loop_context": getattr(_vela_nativevm, "LOOP_CONTEXT", False),
        })

    @unittest.skipUnless("cpp" in BACKENDS, "optional computation VM")
    def test_native_skips_retired_closures_individually(self):
        import _vela_nativevm

        if not getattr(_vela_nativevm, "NUMERIC_CALL", False):
            self.skipTest("older computation VM")
        # Same body and call site, different captures. Only the numeric
        # multiplier can specialize. Both must still run on every iteration.
        src = """!vela 0.4; svg {
            function make(k){return x=>x*k;}
            const funcs=[make("2"),make(3)];
            let total=0;
            for(const f of funcs){
                for(let i=0;i<12;i++){total+=f(i);}
            }
            circle $total 0 1;
        }"""
        vm = Compiler(src, backend="cpp", optimization=1)
        original = vm.numeric_call

        def track(vm, fn, args, at):
            self.assertIsNotNone(getattr(fn, "_numeric", 0), "re-entered retired closure")
            return original(vm, fn, args, at)

        vm.numeric_call = track
        ref = Compiler(src, backend="python")
        self.assertEqual(vm.compile(), ref.compile())
        self.assertEqual((vm.steps, vm.allocated), (ref.steps, ref.allocated))
        self.assertGreater(vm.numeric_stats["calls"], 0)

    def test_ordinary_call_with_mutated_captures(self):
        self.compare("""
            const a=[1,2];
            let f=x=>x+1, gain=1, sum=0;
            function g(i){return gain*f(a[i%2]);}
            for(let i=0;i<32;i++){sum+=g(i);}
            a[1]=7; gain=3; f=x=>x-1;
            for(let i=0;i<32;i++){sum+=g(i);}
            circle $sum 2 1;
        """)

    def test_call_budget_during_and_after_probe(self):
        # Fail inside the first Array.from callback and the fifth direct call.
        self.compare("const a=Array.from({length:16},(_,i)=>i+1);",
                     limits=Limits(steps=20), error="E_BUDGET")
        self.compare("""
            function f(x){return x+1;}
            let sum=0;
            for(let i=0;i<12;i++){sum+=f(i);}
        """, limits=Limits(steps=100), error="E_BUDGET")
        self.compare("""
            function f(x){return Math.abs(x*2-1);}
            const g=x=>f(x);
            let sum=0;
            for(let i=0;i<32;i++){sum+=f(i);}
            circle $(g(sum)) 2 3;
        """, limits=Limits(depth=2), error="E_BUDGET")

    def test_modified_counter_and_array_writes_use_reference_path(self):
        self.compare("""
            const a=[.1];
            !sound 1ms $(s=>{
                let y=0;
                for(let k=0;k<4;k++){k+=1;y+=k;}
                return .01*y;
            });
            !sound 1ms $(s=>{a[0]+=s;return a[0];}) begin=1ms;
            circle $(a[0]) 1 2;
        """, accelerated=False)
