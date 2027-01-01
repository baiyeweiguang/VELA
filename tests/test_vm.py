"""Public Rust VM entry points and observation against unobserved execution."""

import unittest

from vela import Compiler, Limits, VelaError, compile_svg, parse, serialize

from .examples import EXAMPLES
from .test_compile_time import CASES as LANGUAGE_CASES
from .test_drawing_js import CASES as DRAWING_CASES
from .test_execution import CALCULATIONS
from .test_space import CUBE, VIEW, space

HEADER = "vela! 0.3;\n"
SAMPLE = HEADER + "const xs=[2,3,5];svg! n=$(xs.reduce((a,b)=>a+b,0));"


class VMSelectionTests(unittest.TestCase):
    def test_explicit_choice_and_auto(self):
        expected = compile_svg(SAMPLE, backend="rust")
        self.assertEqual(serialize(parse(SAMPLE)), expected)
        for backend in ("rust", "auto"):
            vm = Compiler(SAMPLE, backend=backend)
            out = vm.compile()
            self.assertEqual(out, expected)
            self.assertEqual(vm.manifest(out)["vm"]["used"], "rust")
        with self.assertRaises(ValueError):
            Compiler(SAMPLE, backend="unknown")

    def test_legacy_option_routes_to_rust(self):
        with self.assertWarns(DeprecationWarning):
            vm = Compiler(SAMPLE, backend="python")
        self.assertEqual(vm.manifest(vm.compile())["vm"]["used"], "rust")


class VMParityTests(unittest.TestCase):
    def observe(self, source, trace, *, error=None, cancel_after=None, **options):
        events = []
        checks = 0

        def check():
            nonlocal checks
            checks += 1
            return checks >= cancel_after

        def snapshot(event, document):
            # The syntax event occurs before the document has a root.
            events.append((event, serialize(document) if document.nodes else b""))

        vm = Compiler(
            source,
            seed=47,
            on_step=snapshot if trace else None,
            cancel=check if cancel_after is not None else None,
            **options,
        )
        if error:
            with self.assertRaises(VelaError) as raised:
                vm.compile()
            self.assertEqual(raised.exception.code, error)
            result = raised.exception.diagnostic(source)
            output = serialize(vm.document) if vm.document.nodes else b""
        else:
            output = vm.check() if "duration! " in source else vm.compile()
            result = vm.manifest(output)
            self.assertEqual(result["vm"]["used"], "rust")
            result.pop("numeric")
            if trace:
                self.assertEqual(events[-1][0]["kind"], "document")
                self.assertEqual(events[-1][1], output)
        return {
            "svg": output,
            "report": result,
            "counters": (vm.steps, vm.allocated, vm.node_count, vm.byte_count, checks),
            "random": (vm.seed, vm.active_seed, vm.random_position, vm.random_calls),
            "warnings": [exc.diagnostic(source) for exc in vm.warnings],
            "references": (
                vm.references.ids,
                vm.references.pending,
                vm.references.duplicates,
            ),
        }

    def compare(self, source, **options):
        expected = self.observe(source, False, **options)
        actual = self.observe(source, True, **options)
        for field, value in expected.items():
            self.assertEqual(actual[field], value, field)
        return expected

    def test_host_can_interrupt_after_step(self):
        source = HEADER + "let x=0; const y=x+2; svg!;"
        seen = []

        def hook(event, doc):
            seen.append(event["name"])

        vm = Compiler(source, on_step=hook, cancel=lambda: "let" in seen)
        with self.assertRaises(VelaError) as error:
            vm.compile()
        self.assertEqual(error.exception.code, "E_BUDGET")
        self.assertEqual(error.exception.offset, source.index("const"))
        self.assertNotIn("const", seen)

    def test_rust_executes_without_python_dispatch(self):
        source = (
            HEADER
            + """
            function total(n) {
                let v=0;
                for(let i=0;i<n;i++){ if(i%2){v+=i;} }
                return v;
            }
            macro draw(n){ circle! $(total(n)) 1 2; }
            svg! {draw(9);}
        """
        )
        vm = Compiler(source)
        self.assertIn(b'cx="16"', vm.compile())
        for method in ("call", "eval", "execute", "execute_block"):
            self.assertFalse(hasattr(vm, method))

    def test_deep_block_unwind(self):
        depth = 1500
        src = (
            HEADER
            + "svg! { for(const x of [1,2]) {"
            + "g! {" * depth
            + "circle! r=$x;break;"
            + "}" * depth
            + "rect!; } line!; }"
        )
        out = compile_svg(src)
        self.assertTrue(out.endswith(b'<circle r="1"/>' + b"</g>" * depth + b"<line/></svg>"))

    def test_host_exceptions_keep_identity(self):
        sentinel = RuntimeError("abort from host")

        def stop(*args):
            if not args or args[0]["kind"] == "node":
                raise sentinel

        for hook in ("cancel", "on_step"):
            with self.subTest(hook=hook):
                vm = Compiler(SAMPLE, **{hook: stop})
                with self.assertRaises(RuntimeError) as error:
                    vm.compile()
                self.assertIs(error.exception, sentinel)

    def test_expression_corpus(self):
        # Reuse the existing Node.js oracle corpus without requiring Node.js here.
        for case in [*CALCULATIONS, *DRAWING_CASES, *LANGUAGE_CASES]:
            code, expression, _ = case[-3:]
            with self.subTest(case=case[0] if len(case) == 4 else expression):
                self.compare("vela! 0.2;\n" + code + f"svg! result=$(String({expression}));")

    def test_control_flow_closures_and_macro_commit(self):
        self.compare(
            HEADER
            + """
            const readers=[];
            for(let i=0,j=4; i<4; i++,j--){
                switch(i) {
                    case 0: continue;
                    case 1: readers.push(()=>i);
                    case 2: readers.push(()=>j); break;
                    default: readers.push(()=>i+j);
                }
            }
            function sum([first=0,...rest]) {
                let n=0;
                do { n++; if(n<first){continue;} break; } while(true);
                return rest.length ? n+sum(rest) : n;
            }
            macro marks({r=1,...pen},...xs){
                for(const [i,x] of xs.entries()){
                    g! { circle! $x $i $r ...$pen; if(i===2){return;} }
                }
            }
            const xs=readers.map(f=>f());
            svg! total=$(sum(xs)) { marks({fill:"red"},...xs); rect!; }
        """
        )

    def test_short_circuit_mutation_and_replay(self):
        result = self.compare(
            HEADER
            + """
            seed! 11;
            const xs=[{n:1}]; let i=0;
            const a=null?.[i++]?.(Math.random());
            xs[i++].n+=xs[0].n++;
            xs[0].n ||= Math.random();
            const k=(xs?.slice)?.(0)[0].n;
            const v=Math.random(); seed! 11;
            svg! a=$(String(a)) i=$i k=$k v=$v w=$(Math.random()) {
                seed!;
                characters! $(String(Math.random()));
            }
        """
        )
        self.assertEqual(result["random"], (47, 47, 1, 3))

    def test_visual_boundaries(self):
        for name in ("branches", "dial", "curve", "blink"):
            with self.subTest(name=name):
                source = (EXAMPLES / f"{name}.vela").read_text(encoding="utf-8")
                self.compare(source, strict_refs=True)
        for strict in (True, False):
            with self.subTest(strict=strict):
                self.compare(
                    HEADER
                    + """
                    svg! xmlns:p="urn:outer" {
                        macro usePaint(id) { g! p:attr=$id fill=$(`url(#${id})`); }
                        g! xmlns:p="urn:inner" { usePaint("ink"); usePaint("missing"); }
                        defs! { linearGradient! id=ink; }
                    }
                """,
                    strict_refs=strict,
                    error="E_REFERENCE" if strict else None,
                )

    def test_3d_backend_combinations(self):
        source = space(
            CUBE
            + """
            mesh3! $V $F fill=navy;
            macro label(x){text3! $x 1 2 $(String(x));}
            group3! transform="rotateY(20)" {
                for(const i of [-2,2]) { label(i+Math.random()); }
            }
        """, VIEW + "orbit=-360"
        )
        self.compare(source, projection_digits=3)

    def test_failure_location_and_rollback(self):
        for code, body in (
            ("E_UNINITIALIZED", "function f(){return typeof a;let a;}svg! x=$(f());"),
            ("E_MACRO_CONTEXT", "macro draw(){g!;}svg! x=$(draw());"),
            ("E_TYPE", "function f(){const x=0;x++;}svg! n=$(f());"),
            ("E_TYPE", "svg! n=$(Math.max(...null,missing()));"),
            ("E_TYPE", "svg! n=$((null?.f).x);"),
            ("E_UNSUPPORTED", "svg! n=$(({x:1})['__proto__']);"),
            ("E_DUP_ATTR", "macro draw(){g!;circle! 1 cx=2;}svg!{rect!;draw();}"),
            ("E_3D", 'import * as d from "std:3d";svg!{rect!; d.scene! {d.point! $({x:0,y:0,z:0});emit! $({kind:"unknown"});}}'),
            (
                "E_NAME",
                """
                function bad(x){return [x].map(y=>missing(y));}
                macro m(i){g! id=$(`a${i}`);if(i){circle! r=$(bad(Math.random()));}}
                svg! { for(let i=0;i<3;i++){m(i);} }
            """,
            ),
        ):
            with self.subTest(body=body):
                self.compare(HEADER + body, error=code)

    def test_spread_reserves_slots_before_side_effects(self):
        # Run without hooks to exercise the VM's direct counter updates too.
        source = HEADER + "const xs=[4];svg! n=$(Math.max(Math.random(), ...xs));"

        def observe(numeric, **limits):
            vm = Compiler(source, numeric=numeric, limits=Limits(**limits), seed=4)
            try:
                result = vm.compile()
            except VelaError as error:
                result = error.diagnostic(source)
            return result, vm.steps, vm.allocated, vm.random_calls

        _, steps, allocated, _ = observe(False)
        for limit in [*range(steps + 1), 2**80]:
            with self.subTest(steps=limit):
                self.assertEqual(observe(False, steps=limit), observe(True, steps=limit))
        for limit in [0, allocated - 1, allocated, 2**80]:
            with self.subTest(allocation=limit):
                self.assertEqual(
                    observe(False, allocation=limit), observe(True, allocation=limit)
                )

    def test_budget_boundaries_and_cancel(self):
        src = (
            HEADER
            + """
            const xs=[1,2];
            macro point(x){ circle! $x 1 $(Math.random()); }
            svg! { for(const x of xs){point(x+1);} }
        """
        )
        baseline = self.compare(src)
        steps, allocated, nodes, _, _ = baseline["counters"]
        for field, threshold in (
            ("steps", steps),
            ("allocation", allocated),
            ("nodes", nodes),
            ("output", len(baseline["svg"])),
            ("array", 2),
        ):
            for diff in (-1, 0):
                with self.subTest(limit=field, diff=diff):
                    self.compare(
                        src,
                        limits=Limits(**{field: threshold + diff}),
                        error="E_BUDGET" if diff < 0 else None,
                    )
        for check in (1, 7, 20, 40):
            with self.subTest(cancel_after=check):
                self.compare(src, cancel_after=check, error="E_BUDGET")
        for body, limit in (
            ("function rec(){return rec();}svg! n=$(rec());", Limits(depth=8)),
            ("svg! x=$('😀😀');", Limits(string=3)),
            ("while(true){}svg!;", Limits(steps=25)),
        ):
            with self.subTest(body=body):
                self.compare(HEADER + body, limits=limit, error="E_BUDGET")
