"""Python ownership and conversion cases beyond the cross-host fixtures."""
import gc
import math
import unittest
import weakref
from array import array
from concurrent.futures import ThreadPoolExecutor

from vela import Engine, Limits, VelaError, undefined


PASS = "vela! 0.9; export function pass(x){return x;}"


class PythonExtern(unittest.TestCase):
    def error(self, code, fn, *args):
        with self.assertRaises(VelaError) as caught:
            fn(*args)
        self.assertEqual(caught.exception.code, code)
        return caught.exception

    def test_numbers_and_code_units(self):
        with Engine().instance(PASS) as vm:
            for x in [True, False, None, undefined]:
                self.assertIs(vm.call("pass", x), x)
            self.assertIs(type(vm.call("pass", 1)), float)
            self.assertEqual(vm.call("pass", 2**53 - 1), 2**53 - 1)
            self.assertEqual(math.copysign(1, vm.call("pass", -0.)), -1)
            for x in (2**53, -(2**53 + 1), 10**1000, math.inf, math.nan, "\ud800", object()):
                self.error("E_INPUT", vm.call, "pass", x)
            self.assertEqual(vm.call("pass", "🌊\0海"), "🌊\0海")
            units = vm.call("pass", vm.utf16([0xd800]))
            self.assertEqual(units.kind, "Units")
            self.assertEqual(units.units(), [0xd800])

    def test_input_graph_and_varying_signatures(self):
        graph = {}
        graph["links"] = [graph, graph]
        src = PASS + "export function same(a,b){return a===b;}"
        with Engine().instance(src) as vm:
            self.assertIs(vm.call("same", graph, graph), True)
            self.assertIs(vm.call("same", graph, graph.copy()), False)
            value = vm.call("pass", graph)
            self.assertTrue(value.same(value["links"][0]))
            self.assertTrue(value.identity().same(value["links"][1].identity()))
            self.error("E_INPUT", vm.call, "pass", {1: 2})
            with self.assertRaises(TypeError):
                Engine().register("f", lambda *a: len(a))
        engine = Engine().register("f", lambda *a: a[0] + a[1], arity=2)
        with engine.instance("vela! 0.9; extern function f(a,b); export function run(){return f(1,2);}") as vm:
            self.assertEqual(vm.call("run"), 3)

    def test_buffers_and_expiration(self):
        with Engine().instance(PASS) as vm:
            for kind in ("B", "H", "I", "f", "d"):
                data = array(kind, [1, 2, 3])
                view = memoryview(data)[1:].toreadonly()
                root = vm.call("pass", view)
                self.assertEqual(root.view_info, (kind, data.itemsize, 2))
                buf = root.buffer(1, 1)
                self.assertEqual(buf.format, kind)
                self.assertTrue(buf.readonly)
                self.error("E_HOST", root.buffer, 1, 2)
                data[2] = 99
                self.assertEqual(root.buffer().tolist(), [2, 3])
                root.release()
                self.error("E_HANDLE", root.buffer)
                self.assertEqual(buf.tolist(), [3])
            for data in (memoryview(b"123456")[::2], array("i", [1]), array("d", [math.inf]),
                         memoryview(bytes(4)).cast("B", (2, 2))):
                self.error("E_INPUT", vm.call, "pass", data)
            blob = vm.call("pass", b"\0\xff")
            self.assertEqual(blob.kind, "Bytes")
            self.assertEqual(blob.buffer().tobytes(), b"\0\xff")
        self.error("E_HANDLE", blob.buffer)

    def test_library_values(self):
        src = """vela! 0.9;
        import {catmullRom} from "std:3d";
        extern function echo(x);
        export function make(){
            return echo([Math.abs, [1].values(), new Set(), new Path2D(),
                         catmullRom([[0,0,0],[0,0,1]])]);
        }
        export function pass(x){return echo(x);}"""
        with Engine().register("echo", lambda x: x).instance(src) as vm:
            vals = vm.call("make")
            self.assertEqual([vals[i].kind for i in range(5)],
                             ["Native", "Cursor", "Collection", "Path2D", "Curve"])
            self.assertEqual(vals[0](-2), 2)
            self.assertEqual(vals[4].method("getLength"), 1)
            self.error("E_READONLY", vals[1].method, "next")
            self.assertFalse(vals[2].method("has", 42))
            self.assertEqual(vm.construct("Map").kind, "Collection")
            self.assertEqual(vm.construct("Path2D").kind, "Path2D")
            matrix = [1, 0, 0, 0, 1, 0, 0, 0, 1]
            self.assertEqual(vm.call("pass", vm.matrix(matrix)).elements(), matrix)

    def test_reentry_and_cancellation(self):
        src = """vela! 0.9;
        import {println} from "std:io";
        extern function invoke(f);
        extern function fail();
        export function go(){return invoke(()=>fail());}
        export function looped(){return invoke(looped);}
        export function log(){println(42);}
        export function stop(){println(42);fail();}"""

        def fail():
            raise LookupError("inner reason")

        engine = Engine(limits=Limits(depth=32))
        engine.register("invoke", lambda f: f()).register("fail", fail)
        with engine.instance(src) as vm:
            exc = self.error("E_HOST", vm.call, "go")
            self.assertIsInstance(exc.__cause__, LookupError)
            self.assertIn("inner reason", str(exc))
            self.assertIn("::invoke", str(exc))
            self.assertIn("::fail", str(exc))
            self.assertEqual(exc.diagnostic()["line"], 5)
            self.error("E_HOST", vm.call, "stop")
            self.assertEqual(vm.take_stdout(), b"")
            polls = iter(range(100))
            vm.set_cancel(lambda: next(polls) > 12)
            self.assertIn("cancel", str(self.error("E_BUDGET", vm.call, "looped")))
            vm.reset()
            vm.call("log")
            self.assertEqual(vm.take_stdout(), b"42\n")
            self.assertEqual(vm.take_stdout(), b"")

    def test_callback_cycles_and_thread_affinity(self):
        class Save:
            def __call__(self, obj):
                self.obj = obj

        src = """vela! 0.9; extern function save(x);
        export function make(){const x={};x.self=x;save(x);}"""
        callback = Save()
        vm = Engine().register("save", callback).instance(src)
        callback.vm = vm
        for _ in range(100):
            vm.call("make")
        vm.collect()
        self.assertTrue(callback.obj.same(callback.obj["self"]))
        def foreign():
            with Engine().instance(PASS) as other:
                self.error("E_HANDLE", other.call, "pass", [callback.obj])

        with ThreadPoolExecutor(max_workers=1) as pool:
            pool.submit(foreign).result()
            with self.assertRaises(RuntimeError):
                pool.submit(vm.call, "make").result()
        refs = weakref.ref(vm), weakref.ref(callback), weakref.ref(callback.obj)
        del vm, callback
        gc.collect()
        self.assertTrue(all(ref() is None for ref in refs))

    def test_fragment_and_svg_document(self):
        def combine(factory, pair):
            dot = factory(4)
            self.assertEqual(dot.inspect()["children"][0]["geometry"]["cx"], 4)
            return pair(dot)

        src = """vela! 0.9; extern function make(factory,pair);
        function dot(x){fragment {circle! $x 2 1;}}
        function twice(x){fragment {emit! $x key=first;emit! $x key=second;}}
        const f=make(dot,twice); svg! {emit! $f;}"""
        engine = Engine().register("make", combine)
        for program in (src, engine.build(src)):
            self.assertEqual(engine.svg(program).count("<circle"), 2)

    def test_return_error_location_and_expired_callback(self):
        saved = []

        def bad(x):
            saved.append(x)
            return 2**80

        src = "vela! 0.9;\nextern function bad(x);\nexport function go(){return bad({});}"
        engine = Engine().register("bad", bad)
        with engine.instance(engine.build(src)) as vm:
            exc = self.error("E_INPUT", vm.call, "go")
            self.assertIsInstance(exc.__cause__, OverflowError)
            self.assertEqual(exc.diagnostic()["line"], 3)
            self.assertIn("::bad", str(exc))
            with self.assertRaisesRegex(RuntimeError, "Expired callback scope"):
                saved[0]._scope.kind(saved[0]._local)
        self.error("E_HANDLE", saved[0].identity)

    def test_write_refreshes_new_observations_only(self):
        def paint(x):
            x["x"] = 9
            raise RuntimeError("after write")

        src = """vela! 0.9; extern function paint(target);
        const state={x:2}, alias=state;
        export function draw(){const x=alias.x;return fragment {circle! $x 1 1;};}
        export function fail(){paint(state);}"""
        engine = Engine().register("paint", paint, mutable=["target"])
        for program in (src, engine.build(src)):
            with engine.instance(program) as vm:
                old = vm.call("draw").inspect()
                self.error("E_HOST", vm.call, "fail")
                new = vm.call("draw").inspect()
                self.assertEqual(old["children"][0]["geometry"]["cx"], 2)
                self.assertEqual(new["children"][0]["geometry"]["cx"], 9)

    def test_document_script_stays_in_svg(self):
        src = """vela! 0.9; svg! {
          script! { characters! "document.documentElement.dataset.ready=1"; }
        }"""
        engine = Engine()
        for program in (src, engine.build(src)):
            self.assertIn("document.documentElement.dataset.ready=1", engine.svg(program))
