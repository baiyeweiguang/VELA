"""Run the shared fixtures against an installed VELA wheel."""
import math
import sys
import unittest
from array import array
from pathlib import Path

from vela import Engine, FileModules, Limits, Value, VelaError, undefined
from vela.sdk import _Session


class Shared(unittest.TestCase):
    def program(self, name):
        path = root / f"{name}.{ext}"
        return path.read_bytes() if ext == "vprog" else path.read_text(encoding="utf8")

    def error(self, code, fn, *args):
        with self.assertRaises(VelaError) as caught:
            fn(*args)
        self.assertEqual(caught.exception.code, code)
        return caught.exception

    def test_plain(self):
        self.assertEqual(Engine().run(self.program("plain")), (0, "42\n42\n7\n"))

    def test_extern(self):
        src = self.program("extern")
        calls = []

        def add(a, b):
            calls.append(a)
            return a + b

        engine = Engine().register("sub", lambda a, b: a - b)
        self.assertEqual(self.error("E_BINDING", engine.run, src).diagnostic()["line"], 3)
        bad = Engine().register("add", calls.append).register("sub", add)
        self.assertEqual(self.error("E_SIGNATURE", bad.run, src).diagnostic()["line"], 3)
        self.assertEqual(calls, [])
        engine.register("add", add)
        self.error("E_BINDING", engine.register, "add", add)
        self.assertEqual(engine.run(src), (0, "42\n42\n7\n"))
        self.assertEqual(calls, [20, 20])

    def test_modules(self):
        engine = Engine().register("f", lambda x: x + 1, module="a.vela")
        engine.register("f", lambda x: x - 1, module="b.vela")
        loader = FileModules(root / "modules.vela") if ext == "vela" else None
        self.assertEqual(engine.run(self.program("modules"), modules=loader), (0, "4\n2\n"))

    def test_values(self):
        seen = []

        def echo(x):
            if isinstance(x, Value):
                if x.kind == "Array":
                    self.assertTrue(x[0].same(x[1]))
                    self.assertTrue(x[0]["self"].same(x[0]))
                if x.kind == "Identity":
                    self.assertFalse(x.method("child", 1).same(x.method("child", "1")))
            else:
                seen.append(x)
            return x

        engine = Engine().register("echo", echo).register("copy", lambda x: {"color": x["color"]})
        src = self.program("values")
        with engine.instance(src) as vm, engine.instance(src) as other:
            self.assertIs(vm.call("check"), True)
            self.assertIs(seen[0], False)
            self.assertIs(type(seen[1]), float)
            self.assertEqual(math.copysign(1, seen[2]), -1)
            self.assertEqual(seen[3:], [None, undefined, "中文😃\0"])
            x = vm.call("object")
            self.assertTrue(x.same(vm.call("pass", x)))
            self.assertFalse(x.same(vm.call("object")))
            self.error("E_HANDLE", other.call, "pass", x)
            vm.reset()
            self.error("E_HANDLE", vm.call, "pass", x)

    def test_write(self):
        calls = []

        def paint(x):
            x["nested"]["color"] = "blue"
            raise RuntimeError("after paint")

        def read(a, b):
            self.assertTrue(a.same(b))
            paint(a)

        engine = Engine().register("read", read).register("paint", paint, mutable=["a"])
        engine.register("change", lambda a, b: calls.append(1), mutable=["a"])
        src = self.program("write")
        with engine.instance(src) as vm, engine.instance(src) as other:
            self.error("E_READONLY", vm.call, "direct")
            self.error("E_READONLY", vm.call, "nested")
            buf = memoryview(bytearray(32)).cast("f")
            self.error("E_READONLY", vm.call, "buffers", buf[:4], buf[3:])
            self.assertEqual(calls, [])
            self.error("E_READONLY", vm.call, "readonly")
            self.assertEqual(vm.call("color"), "red")
            exc = self.error("E_HOST", vm.call, "write")
            self.assertEqual(str(exc.__cause__), "after paint")
            self.assertIn("::paint", str(exc))
            self.assertEqual(exc.diagnostic()["line"], 10)
            self.assertEqual(vm.call("color"), "blue")
            self.assertEqual(other.call("color"), "red")

    def test_callbacks(self):
        saved = []
        engine = Engine(limits=Limits(depth=12)).register("save", saved.append)
        engine.register("invoke", lambda fn: fn())
        with engine.instance(self.program("callbacks")) as vm:
            vm.call("make")
            self.assertEqual(saved[0](), 11)
            vm.collect()
            self.assertEqual(saved[0](), 12)
            registered = vm.call("registered")
            closure = vm.call("closure")
            self.assertEqual(registered(closure), 42)
            self.assertEqual(vm.call("forward", registered), 42)
            closure.release()
            registered.release()
            self.assertEqual(vm.call("roundtrip"), 42)
            self.error("E_BUDGET", vm.call, "recurse")
            self.assertEqual(vm.call("roundtrip"), 42)
            vm.reset()
            self.error("E_HANDLE", saved[0])
            vm.call("make")
            saved[1].release()
            self.error("E_HANDLE", saved[1])

    def test_views(self):
        raw = memoryview(bytearray(32))
        a = raw[:16].cast("f")
        rows = [(a, 0), (raw[:16].cast("f"), 0), (raw[12:20].cast("f"), 12),
                (raw[14:18].cast("H"), 14), (raw[16:].cast("f"), 16),
                (raw[8:8].cast("f"), 8), (memoryview(bytearray(16)).cast("f"), 0)]

        def observe(x, y):
            self.assertEqual(x.view_info, ("f", 0, 4))
            self.assertEqual(y.view_info, (b.format, offset, len(b)))
            self.assertEqual(x.same(y), a is b)
            self.assertEqual(x.same_storage(y), a.obj is b.obj)
            self.assertFalse(any(x.buffer()) or any(y.buffer()))
            events.append("observe")
            return [x, y]

        def touch(x, y):
            events.append("touch")
            return 42

        engine = Engine().register("touch", touch, mutable=["a"]).register("observe", observe)
        with engine.instance(self.program("views")) as vm:
            for i, (b, offset) in enumerate(rows):
                with self.subTest(row=i):
                    events = []
                    if i < 4:
                        self.error("E_READONLY", vm.call, "conflict", a, b)
                    else:
                        self.assertEqual(vm.call("conflict", a, b), 42)
                    self.assertIs(vm.call("readonly" if a is b else "distinct", a, b), True)
                    self.assertEqual(events, ["observe"] if i < 4 else ["touch", "observe"])
                    self.assertFalse(any(raw) or any(b))

    def test_batch(self):
        def probe(x):
            self.assertEqual(x.kind, "Typed")
            buf = x.buffer()
            self.assertEqual(buf.format, "f")
            self.assertTrue(buf.readonly)
            self.assertTrue(all(y == .5 for y in buf))
            return len(buf)

        engine = Engine().register("data", lambda n: array("f", [.5]) * int(n)).register("probe", probe)
        with engine.instance(self.program("batch")) as vm:
            for n in (12288, 96000):
                self.assertEqual(vm.call("batch", n), n + 1)
            data = array("H", [1, 2, 3])
            snap = vm.call("pass", memoryview(data)[1:]).buffer()
        data[1] = 9
        self.assertEqual(snap.tolist(), [2, 3])

    def test_pcm(self):
        src = self.program("pcm")
        for bad in (False, True):
            calls = []

            def read(start, count):
                calls.append((start, count))
                pcm = array("f", [1, -1, .5, -.5, 0, 0])
                return pcm[:0] if bad else pcm[int(start)*2:int(start+count)*2]

            engine = Engine().register("read", read)
            engine.register("source", lambda f: dict(sampleRate=48000, channels=2, frames=3, read=f))
            args = src, 1 / 48000, 2 / 48000
            if bad:
                self.error("E_AUDIO_SAMPLE", engine.audio_events, *args)
            else:
                self.assertEqual(engine.audio_events(*args), [[.5, -.5, 0, 0]])
            self.assertEqual(calls, [(1, 2)])

    def test_fragment(self):
        def make(factory, oscillator):
            dot = factory(4)
            self.assertEqual(dot.kind, "Fragment")
            self.assertEqual(oscillator(440).kind, "Wave")
            return dot

        svg = Engine().register("make", make).svg(self.program("fragment"))
        self.assertEqual(svg.count("<circle"), 2)

    def test_media(self):
        calls = []

        def once(x):
            calls.append(x)
            return x

        engine = Engine().register("once", once)
        src = self.program("media")
        if ext == "vela":
            engine.build(src)
            self.error("E_STAGE_EFFECT", engine.build, self.program("changing"))
        # Stop after prepare/load, before scene binding.
        with _Session(engine, src, None):
            self.assertEqual(calls, [])
        with engine.scene(src) as scene:
            frames = [scene.frame(t) for t in (2, 0, 1, 2)]
        self.assertEqual(frames[0], frames[3])
        self.assertNotEqual(frames[0], frames[1])
        self.assertEqual(calls, [2, 3])
        self.assertIn("animate", engine.svg(src))
        self.assertEqual(calls, [2, 3, 2, 3])


if __name__ == "__main__":
    root, ext = Path(sys.argv[1]), sys.argv[2]
    if ext not in ("vprog", "vela"):
        raise ValueError(ext)
    unittest.main(argv=sys.argv[:1], verbosity=2)
