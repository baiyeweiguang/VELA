"""Numeric execution, array scalarization and guarded three-component operations."""

import importlib.util
import unittest

from vela import Compiler, Limits, VelaError, compile_media
from vela.__main__ import arguments

from .test_numeric_engine import BACKENDS

HEADER = '!vela 0.5; import {dot as product,cross,normalize} from "std:3d"; svg {'


class NumericOptions(unittest.TestCase):
    def test_execution_and_svg_encoding_are_independent(self):
        source = """!vela 0.5; svg {
            const pair=x=>[x+1,x*2];
            const a=Array.from({length:48},(_,i)=>{
                const [x,y]=pair(i), v=[y-x,x+y];
                return [v[0]*v[1],v.length];
            });
            polyline $a;
            !space3d { rect -1 -1 0 2 2 fill=blue; }
        }"""
        for backend in BACKENDS:
            for level in range(3):
                options = dict(backend=backend, seed=17, optimization=level)
                ref = Compiler(source, numeric=False, **options)
                vm = Compiler(source, **options)
                self.assertEqual(vm.compile(), ref.compile())
                self.assertEqual((vm.steps, vm.allocated), (ref.steps, ref.allocated))
                self.assertEqual(ref.numeric_stats["calls"], 0)
                self.assertEqual(vm.numeric_stats["calls"], 47)
        args = arguments(["compile", "-", "--no-numeric", "--jobs", "1", "-O2"])
        self.assertEqual((args.numeric, args.jobs, args.optimization), (False, 1, 2))
        with self.assertRaises(ValueError):
            Compiler(source, numeric=1)


@unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "std:3d needs native extension")
class Vectors(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import _vela_native3d as module

        if not hasattr(module, "VectorBlock"):
            raise unittest.SkipTest("older native extension")

    def compare(self, body, *, error=None, limits=None):
        src = HEADER + body + "}"
        expected = None
        for backend in BACKENDS:
            for numeric in (False, True):
                vm = Compiler(src, seed=71, backend=backend, numeric=numeric, limits=limits)
                if error:
                    with self.assertRaises(VelaError) as raised:
                        vm.compile()
                    self.assertEqual(raised.exception.code, error)
                    result = raised.exception.diagnostic(src)
                else:
                    result = vm.compile()
                actual = result, vm.audio, vm.steps, vm.allocated, vm.random_calls
                if expected is None:
                    expected = actual
                self.assertEqual(actual, expected)
                if not error:
                    self.assertEqual(vm.numeric_stats["vector_calls"] > 0, numeric)
                    self.assertEqual(vm.numeric_stats["calls"] > 0, numeric)
                    if not numeric:
                        count = vm.backend3d.counters["model_calls"]
                    else:
                        self.assertEqual(vm.backend3d.counters["model_calls"], count)
        return vm

    def test_forwarded_arrays_destructuring_alias_and_trig(self):
        self.compare("""
            const points=Array.from({length:40},(_,i)=>[i,1+i*i,2]);
            const up=[0,1,0], unit=v=>normalize(v);
            function f(p){
                const u=unit(p), [x,y,z]=cross(u,up);
                const v=[Math.sin(x),y/2,z-1];
                return [product(v,u),normalize(v)[2]];
            }
            const a=points.map(f);
            a[1][0]=99;
            up[0]=.7;
            const b=points.map(f);
            text { !text $(JSON.stringify([a,b])); }
        """)

    def test_table_reads_recurrence_and_audio(self):
        self.compare("""
            let p=.01;
            const a=[[5e-324,1e-323,5e-324],[1,2,3]];
            !sound 1ms $((t,n)=>{
                const x=normalize(a[n%2]);
                p=.6*p+.1*product(x,[1,0,-1]);
                return [p,x[1]/4];
            });
            circle $p 1 2;
        """)

    def test_vector_callback_inside_audio_graph(self):
        source = """!vela 0.5;
            import {dot,normalize} from "std:3d";
            import {gain,noise} from "std:audio";
            svg {
                const wave=(s,n)=>dot(normalize([s,1,n]),[noise(n,4),.1,.2]);
                !sound 2ms $(gain(wave,.25));
            }"""
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                ref = compile_media(source, backend=backend, numeric=False)
                fast = compile_media(source, backend=backend)
                self.assertEqual(fast.audio, ref.audio)
                self.assertEqual(fast.manifest["budget_used"], ref.manifest["budget_used"])
                for media in (ref, fast):
                    calls = media.manifest["backend3d"]["counters"]["model_calls"]
                    self.assertEqual(calls, 2 * media.audio.frames)
                self.assertEqual(ref.manifest["numeric"]["vector_calls"], 0)
                self.assertGreater(fast.manifest["numeric"]["vector_calls"], 0)

    def test_ordinary_call_rechecks_captured_lists(self):
        self.compare("""
            const a=[1,2,3];
            function f(x){return product(a,normalize([x,4,5]));}
            let s=0;
            for(let i=0;i<40;i++){a[0]=i;s+=f(i);}
            circle $s 0 1;
        """)

    def test_late_failure_and_budget_use_original_source(self):
        source = """
            const f=p=>product(normalize(p),[1,2,3]);
            const a=Array.from({length:32},(_,i)=>[i,1,2]);
            a[28]=INVALID;
            const b=a.map(f);
        """
        for value in ("[0,0,0]", "[1,2]", "[0,1,true]", "[1e25,1,1]"):
            self.compare(source.replace("INVALID", value), error="E_TYPE")
        source = source.replace("INVALID", "[1,2,3]")
        ref = self.compare(source)
        self.compare(source, error="E_BUDGET", limits=Limits(steps=ref.steps - 6))
        self.compare(source, error="E_BUDGET", limits=Limits(allocation=ref.allocated - 200))
