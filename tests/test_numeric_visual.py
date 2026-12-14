"""Check numeric batches against ordinary calls with the same SVG optimizations."""

import importlib.util
import unittest

from vela import Compiler, Limits, VelaError

BACKENDS = ("python", "cpp") if importlib.util.find_spec("_vela_nativevm") else ("python",)


class NumericVisualTests(unittest.TestCase):
    def compare(self, body, *, batches=1, error=False, limits=None):
        source = '!vela 0.4; svg "0 0 100 100" {' + body + "}"
        reference = None
        for backend in BACKENDS:
            # Cancellation polling forces ordinary VM calls, leaving projection
            # and serialization at the same optimization level in both runs.
            for cancel in (lambda: False, None):
                vm = Compiler(
                    source, backend=backend, backend3d="python", optimization=1,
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
                self.assertEqual(vm.numeric_stats["batches"], batches if cancel is None else 0)
        return result

    def test_points_and_reduce(self):
        self.compare("""
            const a=Array.from({length:32},(_,i)=>[i,i*i]);
            const p=a.map(([x,y])=>[x-1,y/2]);
            const z=p.reduce((sum,[x,y])=>sum+x*y,0);
            p[10][1]=35;
            polyline $p; circle $z 0 1;
        """, batches=3)

    def test_array_batch_cutoffs_count_callback_invocations(self):
        for backend in BACKENDS:
            limit = 16 if backend == "cpp" else 4
            # Without an initial value reduce calls the callback once less.
            for size, batches in ((limit - 1, 0), (limit, 3), (limit + 1, 4)):
                with self.subTest(backend=backend, size=size):
                    src = f"""!vela 0.4; svg {{
                        const a=Array.from({{length:{size}}},(_,i)=>i);
                        const b=a.map(x=>x*2);
                        const x=b.reduce((s,v)=>s+v), y=b.reduce((s,v)=>s+v,0);
                        circle $x $y 1;
                    }}"""
                    ref = Compiler(src, backend=backend, optimization=1, cancel=lambda: False)
                    vm = Compiler(src, backend=backend, optimization=1)
                    self.assertEqual(vm.compile(), ref.compile())
                    self.assertEqual((vm.steps, vm.allocated), (ref.steps, ref.allocated))
                    self.assertEqual(vm.numeric_stats["batches"], batches)

    def test_short_timeline_keeps_its_own_cutoff(self):
        self.compare("!timeline samples=3 dur=1s {g {animate cx values=$(t=>10*t);}}")

    def test_late_type_change_and_capture_between_batches(self):
        self.compare("""
            const a=Array.from({length:32},(_,i)=>i);
            let k=2, total=0;
            const f=x=>{total+=k; return x+total;}, b=a.map(f);
            k=3;
            a[17]="s";
            text { !text $(b.join(",")); !text $(a.map(f).join(",")); !text $total; }
        """, batches=3)

    def test_mutable_loop_bound(self):
        body = """
            const p=Array.from({length:32},(_,i)=>{
                let n=4, y=0;
                for(let k=0;k<n;k++){n-=1; y+=k;}
                return [i,y];
            });
            polyline $p;
        """
        for stop in ("n", "(n)"):
            with self.subTest(stop=stop):
                self.compare(body.replace("k<n", "k<" + stop), batches=0)

    def test_timeline_and_flat_transforms(self):
        for node in (
            'g {animateTransform transform rotate values=$((t,i)=>[30*Math.sin(t),i,20]);}',
            'g transform=$(t=>[1,0,0,1,10*t,-2*t]);',
            '!space3d {!camera eye=$(t=>[t,0,10]); point 0 1 0;}',
            '!space3d {!intrinsic fx=$(t=>100+10*t) fy=100; point 1 0 0;}',
            '!space3d {!light direction=$(t=>[t,0,1]); point 0 1 0;}',
            '!space3d {point 0 1 0 transform=$(t=>[1,0,0,0,0,1,0,0,0,0,1,0,2*t,0,0,1]);}',
        ):
            with self.subTest(node=node):
                self.compare("!timeline samples=32 dur=2s {" + node + "}")

    def test_interleaved_captures_and_side_effects(self):
        self.compare("""
            let x=0;
            !timeline samples=32 dur=2s { !space3d {
                !camera eye=$(t=>[x,0,10]) target=$(t=>{x+=t;return [x,0,0];});
                point 0 0 0;
            }}
            const v=Array.from({length:32},(_,i)=>{x+=i;return Math.random()+x;});
            circle $x $(v[31]) 1;
        """, batches=0)

    def test_keyframe_and_budget_diagnostics(self):
        body = "!timeline samples=32 dur=2s {g {animate cx values=$((t,i)=>1/(i-23));}}"
        for limits in (None, Limits(steps=200), Limits(allocation=8400)):
            with self.subTest(limits=limits):
                info = self.compare(body, error=True, limits=limits)
                self.assertGreater(info["keyframe"], 0)
                if limits is None:
                    self.assertEqual(info["keyframe"], 23)
