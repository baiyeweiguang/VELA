"""Compare the installed computation VM with the independent Python interpreter."""

import importlib.util
import json
import os
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler, Limits, VelaError, compile_svg, parse, serialize
from vela.__main__ import main

from .examples import EXAMPLE_OPTIONS, EXAMPLES, compiling_sample
from .test_compile_time import CASES as LANGUAGE_CASES
from .test_drawing_js import CASES as DRAWING_CASES
from .test_execution import CALCULATIONS
from .test_space import CUBE, space

NATIVE = importlib.util.find_spec("_vela_nativevm") is not None
HEADER = "!vela 0.3;\n"
SAMPLE = HEADER + "const xs=[2,3,5];svg n=$(xs.reduce((a,b)=>a+b,0));"


class VMSelectionTests(unittest.TestCase):
    def test_explicit_choice_and_auto(self):
        with patch.dict(os.environ, VELA_BACKEND="cpp"):
            expected = compile_svg(SAMPLE, backend="python")
            self.assertEqual(serialize(parse(SAMPLE, backend="python")), expected)
            vm = Compiler(SAMPLE, backend="auto")
            out = vm.compile()
            self.assertEqual(out, expected)
            self.assertEqual(vm.manifest(out)["vm"]["used"], "cpp" if NATIVE else "python")
            if NATIVE:
                self.assertEqual(serialize(parse(SAMPLE)), expected)
            else:
                with self.assertRaises(VelaError) as error:
                    compile_svg(SAMPLE)
                self.assertEqual(error.exception.code, "E_BACKEND")
        with self.assertRaises(ValueError):
            Compiler(SAMPLE, backend="unknown")

    def test_missing_or_broken_extension(self):
        missing = ModuleNotFoundError(name="_vela_nativevm")
        with (
            patch("vela.vm.backend.import_module", side_effect=missing),
            patch("vela.vm.backend.find_spec", return_value=None),
        ):
            for mode in ("python", "auto"):
                vm = Compiler(SAMPLE, backend=mode)
                self.assertEqual(vm.manifest(vm.compile())["vm"]["used"], "python")
            with self.assertRaises(VelaError) as error:
                compile_svg(SAMPLE, backend="cpp")
            self.assertEqual(error.exception.code, "E_BACKEND")
        for problem in (missing, ImportError("missing dependency"), OSError("broken binary")):
            with (
                patch("vela.vm.backend.import_module", side_effect=problem),
                patch("vela.vm.backend.find_spec", return_value=object()),
                self.assertRaises(VelaError) as error,
            ):
                compile_svg(SAMPLE, backend="auto")
            self.assertEqual(error.exception.code, "E_BACKEND")

    def test_cli_overrides_environment_independently_of_3d(self):
        with TemporaryDirectory() as folder, patch.dict(os.environ, VELA_BACKEND="cpp"):
            src = Path(folder) / "test.vela"
            src.write_text(space("point 1 2 3;"), encoding="utf-8")
            target = src.with_suffix(".json")
            for backend in ("python", "cpp") if NATIVE else ("python",):
                args = [
                    "check",
                    str(src),
                    "--manifest",
                    str(target),
                    "--backend",
                    backend,
                    "--3d-backend",
                    "python",
                ]
                self.assertEqual(main(args), 0)
                report = json.loads(target.read_text(encoding="utf-8"))
                self.assertEqual(report["vm"]["requested"], backend)
                self.assertEqual(report["vm"]["used"], backend)
                self.assertEqual(report["backend3d"]["used"], "python")


@unittest.skipUnless(NATIVE, "install the optional computation VM")
class VMParityTests(unittest.TestCase):
    def observe(self, source, backend, *, error=None, cancel_after=None, **options):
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
            backend=backend,
            seed=47,
            on_step=snapshot,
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
            output = vm.compile()
            result = vm.manifest(output)
            info = result.pop("vm")
            self.assertEqual((info["requested"], info["used"]), (backend, backend))
            result.pop("backend")
        self.assertEqual(vm.stack, [])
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
            "steps": events,
        }

    def compare(self, source, *, backend3d="python", **options):
        expected = self.observe(source, "python", backend3d=backend3d, **options)
        actual = self.observe(source, "cpp", backend3d=backend3d, **options)
        for field, value in expected.items():
            self.assertEqual(actual[field], value, field)
        return expected

    def test_all_example_programs(self):
        # Hold the geometry engine fixed so any discrepancy is attributable to
        # computation. Avoid serializing a multi-megabyte document at each event.
        geometry = "cpp" if importlib.util.find_spec("_vela_native3d") else "python"
        for path in sorted(EXAMPLES.glob("*.vela")):
            source = path.read_text(encoding="utf-8")
            with self.subTest(example=path.stem), compiling_sample(self, source):
                expected = path.with_suffix(".svg").read_bytes()
                reports = []
                for backend in ("python", "cpp"):
                    events = []
                    compiler = Compiler(
                        source, seed=42, strict_refs=True, backend=backend, backend3d=geometry,
                        on_step=lambda event, doc, events=events: events.append(event),
                        **EXAMPLE_OPTIONS.get(path.stem, {}),
                    )
                    out = compiler.compile()
                    self.assertEqual(out, expected)
                    report = compiler.manifest(out)
                    info = report.pop("vm")
                    self.assertEqual(info["used"], backend)
                    report.pop("backend")
                    reports.append((report, compiler.allocated, events))
                self.assertEqual(*reports)

    def test_host_can_interrupt_after_step(self):
        source = HEADER + "let x=0; const y=x+2; svg;"
        def run(backend, interrupt):
            def hook(event, doc):
                if event["name"] == "let":
                    if interrupt == "cancel":
                        vm.cancel = lambda: True
                    else:
                        vm.limits = Limits(steps=vm.steps)

            vm = Compiler(source, backend=backend, on_step=hook)
            with self.assertRaises(VelaError) as error:
                vm.compile()
            self.assertEqual(error.exception.code, "E_BUDGET")
            self.assertEqual(error.exception.offset, source.index("const"))
            self.assertEqual(vm.stack, [])
            for method in ("call", "eval", "execute", "execute_block"):
                self.assertNotIn(method, vars(vm))

        for interrupt in ("cancel", "budget"):
            for backend in ("python", "cpp"):
                with self.subTest(interrupt=interrupt, backend=backend):
                    run(backend, interrupt)

    def test_cpp_executes_without_python_dispatch(self):
        source = (
            HEADER
            + """
            function total(n) {
                let v=0;
                for(let i=0;i<n;i++){ if(i%2){v+=i;} }
                return v;
            }
            macro draw(n){ circle $(total(n)) 1 2; }
            svg {draw(9);}
        """
        )
        expected = compile_svg(source, backend="python")

        def unexpected(*args, **kwargs):
            raise AssertionError("native execution re-entered the reference interpreter")

        with patch.multiple(
            "vela.vm.runtime.Runtime",
            eval=unexpected,
            statement=unexpected,
            execute=unexpected,
            loop=unexpected,
            call=unexpected,
        ):
            self.assertEqual(compile_svg(source, backend="cpp"), expected)

    def test_deep_block_unwind(self):
        depth = 1500
        src = (
            HEADER
            + "svg { for(const x of [1,2]) {"
            + "g {" * depth
            + "circle r=$x;break;"
            + "}" * depth
            + "rect; } line; }"
        )
        expected = compile_svg(src, backend="python")
        self.assertEqual(compile_svg(src, backend="cpp"), expected)

    def test_host_exceptions_keep_identity(self):
        def exercise(backend, hook):
            sentinel = RuntimeError("abort from host")

            def stop(*args):
                if vm.stack or (args and args[0]["kind"] == "node"):
                    raise sentinel
                return False

            vm = Compiler(SAMPLE, backend=backend, **{hook: stop})
            with self.assertRaises(RuntimeError) as error:
                vm.compile()
            self.assertIs(error.exception, sentinel)
            self.assertEqual(vm.stack, [])

        for backend in ("python", "cpp"):
            for hook in ("cancel", "on_step"):
                with self.subTest(backend=backend, hook=hook):
                    exercise(backend, hook)

    def test_expression_corpus(self):
        # Reuse the existing Node.js oracle corpus without requiring Node.js here.
        for case in [*CALCULATIONS, *DRAWING_CASES, *LANGUAGE_CASES]:
            code, expression, _ = case[-3:]
            with self.subTest(case=case[0] if len(case) == 4 else expression):
                self.compare("!vela 0.2;\n" + code + f"svg result=$(String({expression}));")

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
                    g { circle $x $i $r ...pen; if(i===2){return;} }
                }
            }
            const xs=readers.map(f=>f());
            svg total=$(sum(xs)) { marks({fill:"red"},...xs); rect; }
        """
        )

    def test_short_circuit_mutation_and_replay(self):
        result = self.compare(
            HEADER
            + """
            !seed 11;
            const xs=[{n:1}]; let i=0;
            const a=null?.[i++]?.(Math.random());
            xs[i++].n+=xs[0].n++;
            xs[0].n ||= Math.random();
            const k=(xs?.slice)?.(0)[0].n;
            const v=Math.random(); !seed 11;
            svg a=$(String(a)) i=$i k=$k v=$v w=$(Math.random()) {
                !seed;
                !text $(String(Math.random()));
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
                    svg xmlns:p="urn:outer" {
                        macro usePaint(id) { g p:attr=$id fill=$(`url(#${id})`); }
                        g xmlns:p="urn:inner" { usePaint("ink"); usePaint("missing"); }
                        defs { linearGradient id=ink; }
                    }
                """,
                    strict_refs=strict,
                    error="E_REFERENCE" if strict else None,
                )

    def test_3d_backend_combinations(self):
        source = space(
            "!orbit -360 samples=5;"
            + CUBE
            + """
            mesh $V $F fill=navy;
            macro label(x){text $x 1 2 { !text $(String(x)); }}
            g transform="rotateY(20)" {
                for(const i of [-2,2]) { label(i+Math.random()); }
            }
        """
        )
        self.compare(source, projection_digits=3)
        if importlib.util.find_spec("_vela_native3d"):
            self.compare(source, backend3d="cpp", projection_digits=3)

    def test_failure_location_and_rollback(self):
        for code, body in (
            ("E_UNINITIALIZED", "function f(){return typeof a;let a;}svg x=$(f());"),
            ("E_MACRO_CONTEXT", "macro draw(){g;}svg x=$(draw());"),
            ("E_TYPE", "function f(){const x=0;x++;}svg n=$(f());"),
            ("E_TYPE", "svg n=$(Math.max(...null,missing()));"),
            ("E_TYPE", "svg n=$((null?.f).x);"),
            ("E_UNSUPPORTED", "svg n=$(({x:1})['__proto__']);"),
            ("E_DUP_ATTR", "macro draw(){g;circle 1 cx=2;}svg{rect;draw();}"),
            ("E_3D", "svg{rect; !space3d{point 0 0 0;unknown;}}"),
            (
                "E_NAME",
                """
                function bad(x){return [x].map(y=>missing(y));}
                macro m(i){g id=$(`a${i}`);if(i){circle r=$(bad(Math.random()));}}
                svg { for(let i=0;i<3;i++){m(i);} }
            """,
            ),
        ):
            with self.subTest(body=body):
                self.compare(HEADER + body, error=code)

    def test_spread_reserves_slots_before_side_effects(self):
        # Run without hooks to exercise the VM's direct counter updates too.
        source = HEADER + "const xs=[4];svg n=$(Math.max(Math.random(), ...xs));"

        def observe(backend, **limits):
            vm = Compiler(source, backend=backend, limits=Limits(**limits), seed=4)
            try:
                result = vm.compile()
            except VelaError as error:
                result = error.diagnostic(source)
            return result, vm.steps, vm.allocated, vm.random_calls

        _, steps, allocated, _ = observe("python")
        for limit in [*range(steps + 1), 2**80]:
            with self.subTest(steps=limit):
                self.assertEqual(observe("python", steps=limit), observe("cpp", steps=limit))
        for limit in [0, allocated - 1, allocated, 2**80]:
            with self.subTest(allocation=limit):
                self.assertEqual(
                    observe("python", allocation=limit), observe("cpp", allocation=limit)
                )

    def test_budget_boundaries_and_cancel(self):
        src = (
            HEADER
            + """
            const xs=[1,2];
            macro point(x){ circle $x 1 $(Math.random()); }
            svg { for(const x of xs){point(x+1);} }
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
            ("function rec(){return rec();}svg n=$(rec());", Limits(depth=8)),
            ("svg x=$('😀😀');", Limits(string=3)),
            ("while(true){}svg;", Limits(steps=25)),
        ):
            with self.subTest(body=body):
                self.compare(HEADER + body, limits=limit, error="E_BUDGET")
