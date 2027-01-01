"""Check numeric batches against ordinary calls with the same SVG optimizations."""

import unittest

from vela import Compiler, Limits, VelaError

from .test_audio import BACKENDS


class NumericVisualTests(unittest.TestCase):
    def compare(self, body, *, error=False, limits=None):
        source = 'vela! 0.4; import * as d from "std:3d"; svg! "0 0 100 100" {' + body + "}"
        reference = None
        for backend in BACKENDS:
            # Cancellation polling forces ordinary VM calls, leaving projection
            # and serialization at the same optimization level in both runs.
            for cancel in (lambda: False, None):
                vm = Compiler(
                    source, backend=backend, optimization=1,
                    seed=42, cancel=cancel, limits=limits,
                )
                if error:
                    with self.assertRaises(VelaError) as raised:
                        vm.compile()
                    result = raised.exception.diagnostic(source)
                else:
                    result = vm.compile()
                data = result, vm.steps, vm.allocated, vm.random_calls
                if reference is None:
                    reference = data
                self.assertEqual(data, reference, backend)
                if not error:
                    self.assertEqual(vm.numeric_stats["enabled"], cancel is None)
        return result

    def test_points_and_reduce(self):
        self.compare("""
            const a=Array.from({length:32},(_,i)=>[i,i*i]);
            const p=a.map(([x,y])=>[x-1,y/2]);
            const z=p.reduce((sum,[x,y])=>sum+x*y,0);
            p[10][1]=35;
            polyline! $p; circle! $z 0 1;
        """)

    def test_array_batch_cutoffs_count_callback_invocations(self):
        for backend in BACKENDS:
            limit = 16 if backend == "rust" else 4
            # Without an initial value reduce calls the callback once less.
            for size in (limit - 1, limit, limit + 1):
                with self.subTest(backend=backend, size=size):
                    src = f"""vela! 0.4; import * as d from "std:3d"; svg! {{
                        const a=Array.from({{length:{size}}},(_,i)=>i);
                        const b=a.map(x=>x*2);
                        const x=b.reduce((s,v)=>s+v), y=b.reduce((s,v)=>s+v,0);
                        circle! $x $y 1;
                    }}"""
                    ref = Compiler(src, backend=backend, optimization=1, cancel=lambda: False)
                    vm = Compiler(src, backend=backend, optimization=1)
                    self.assertEqual(vm.compile(), ref.compile())
                    self.assertEqual((vm.steps, vm.allocated), (ref.steps, ref.allocated))
                    self.assertEqual(ref.numeric_stats["calls"], 0)

    def test_late_type_change_and_capture_between_batches(self):
        self.compare("""
            const a=Array.from({length:32},(_,i)=>i);
            let k=2, total=0;
            const f=x=>{total+=k; return x+total;}, b=a.map(f);
            k=3;
            a[17]="s";
            text! { characters! $(b.join(",")); characters! $(a.map(f).join(",")); characters! $total; }
        """)

    def test_mutable_loop_bound(self):
        body = """
            const p=Array.from({length:32},(_,i)=>{
                let n=4, y=0;
                for(let k=0;k<n;k++){n-=1; y+=k;}
                return [i,y];
            });
            polyline! $p;
        """
        for stop in ("n", "(n)"):
            with self.subTest(stop=stop):
                self.compare(body.replace("k<n", "k<" + stop))

    def test_flat_transforms_and_camera_fields(self):
        self.compare("""
            const values=Array.from({length:32},(_,i)=>i/32);
            for(const [i,t] of values.entries()){
                g! transform=$(rotate(30*Math.sin(t),i,20)) {circle! 0 0 1;}
                d.scene! camera=$({eye:[t,0,10],fx:100+10*t,fy:100,light:[t,0,1]}) {
                    d.point! $({x:0,y:1,z:0,transform:[1,0,0,0,0,1,0,0,0,0,1,0,2*t,0,0,1]});
                }
            }
        """)

    def test_interleaved_captures_and_side_effects(self):
        self.compare("""
            let x=0;
            d.scene! camera=$({eye:[x,0,10],target:[++x,0,0]}) {
                d.point! $({x:0,y:0,z:0});
            }
            const v=Array.from({length:32},(_,i)=>{x+=i;return Math.random()+x;});
            circle! $x $(v[31]) 1;
        """)

    def test_geometry_and_budget_diagnostics(self):
        body = "const p=Array.from({length:32},(_,i)=>[i,1/(i-23)]); polyline! $p;"
        for limits in (None, Limits(steps=200), Limits(allocation=8400)):
            with self.subTest(limits=limits):
                self.compare(body, error=True, limits=limits)
