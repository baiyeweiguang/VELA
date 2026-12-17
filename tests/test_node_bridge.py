"""Compiler integration tests for the Node worker lifetime and value boundary."""

import os
import shutil
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import FileModules, Limits, VelaError, compile_svg


def compatible_node():
    node = shutil.which("node")
    if node:
        probe = "process.exit(require('node:module').registerHooks ? 0 : 1)"
        result = subprocess.run([node, "-e", probe], capture_output=True, timeout=10)
        if result.returncode == 0:
            return os.path.abspath(node)


NODE = compatible_node()


class InputTests(unittest.TestCase):
    def test_requires_an_explicit_absolute_executable(self):
        source = '!vela 0.7;import {f} from "npm:unused";svg;'
        with TemporaryDirectory() as folder:
            entry = Path(folder, "main.vela")
            entry.write_text(source, encoding="utf-8")
            missing = Path(folder, "missing-node")
            for executable in (None, False, "", "node", Path("./node"), missing):
                with self.subTest(path=executable), self.assertRaises(VelaError) as error:
                    compile_svg(source, modules=FileModules(entry), node=executable)
                self.assertEqual(error.exception.offset, source.index('"npm:unused"'))
                self.assertEqual(error.exception.code, "E_NODE")
                if executable != missing:
                    self.assertIn("absolute", str(error.exception))


@unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
class WorkerTests(unittest.TestCase):
    prefix = '!vela 0.7;import {f} from "./module #一.mjs";'

    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name, "module #一.mjs")
        self.entry = Path(folder.name, "main.vela")

    def compile(self, script, body="svg out=$(f());", **options):
        self.path.write_text(script, encoding="utf-8")
        source = self.prefix + body
        self.entry.write_text(source, encoding="utf-8")
        return compile_svg(source, modules=FileModules(self.entry), node=NODE, **options)

    def failure(self, script, code="E_NODE", **options):
        with self.assertRaises(VelaError) as error:
            self.compile(script, **options)
        self.assertEqual(error.exception.code, code, str(error.exception))
        source = self.entry.read_text(encoding="utf-8")
        self.assertEqual(error.exception.offset, source.index("f()") + 1)
        return error.exception

    def test_binary_round_trip_order_logging_and_one_worker(self):
        # Exceed the socket and pipe buffers, both for frames and logs.
        script = r"""
            import {writeSync} from "node:fs";
            writeSync(1, Buffer.alloc(256000));
            console.error("ignored");
            let count = 0;
            export function f(value) {
                if (++count === 1) return {
                    raw: Buffer.alloc(2 ** 21, Buffer.from(Array.from({length:256}, (_, i) => i))),
                    text: "😀\ud800", nested: [null, true, 1e300, -0],
                    "2": Buffer.from("two"), "1": Buffer.from("one"), tail: Buffer.alloc(0)
                };
                if (count === 2) {
                    const {raw, text, nested, tail} = value;
                    if (!Buffer.isBuffer(raw) || raw.length !== 2 ** 21 ||
                        raw.some((b,i) => b !== (i & 255)) ||
                        text !== "😀\ud800" || nested[0] !== null || nested[1] !== true ||
                        nested[2] !== 1e300 || !Object.is(nested[3], -0) ||
                        value[1].toString() !== "one" || value[2].toString() !== "two" ||
                        !Buffer.isBuffer(tail) || tail.length) throw Error("Lost data");
                    return [raw.subarray(1), new Uint8Array([1,2,3,4]).subarray(1,3)];
                }
                if (value[0].length !== 2 ** 21 - 1 || value[0][0] !== 1 ||
                    value[1].toString("hex") !== "0203") throw Error("Bad slices");
                return count;
            }
        """
        with patch.dict(os.environ, NODE_OPTIONS="--not-a-node-option"):
            self.assertIn(b'out="3"', self.compile(script, 'svg out=$(f(f(f())));'))

    def test_mixed_typed_slices_round_trip_by_value(self):
        script = """
            export function f(values) {
                if (!values) {
                    const a = new Float32Array([NaN, 1.25, -0, Infinity]).subarray(1, 3);
                    queueMicrotask(() => a.fill(0));
                    return [new Uint8Array([1, 2, 3]).subarray(1, 2), {
                        a, b: new Float64Array([0, Math.PI, Number.MIN_VALUE]).subarray(1),
                        c: new Uint16Array([42, 65535, 0]).subarray(1),
                        d: new Uint32Array([9, 0xffffffff, 7]).subarray(1, 2),
                        empty: a.subarray(1, 1)
                    }, Buffer.from("end")];
                }
                const [head, {a, b, c, d, empty}, end] = values;
                if (!Buffer.isBuffer(head) || !Buffer.isBuffer(end) ||
                    !(a instanceof Float32Array) || !(b instanceof Float64Array) ||
                    !(c instanceof Uint16Array) || !(d instanceof Uint32Array) ||
                    !(empty instanceof Float32Array) || empty.length !== 0 ||
                    head.toString("hex") !== "02" || end.toString() !== "end" ||
                    a[0] !== 1.25 || !Object.is(a[1], -0) || b[0] !== Math.PI || b[1] !== Number.MIN_VALUE ||
                    c[0] !== 65535 || c[1] !== 0 || d[0] !== 0xffffffff)
                    throw Error("Lost typed array data");
                for (const v of [head, a, b, c, d, empty, end]) {
                    if (v.byteOffset || v.buffer.byteLength !== v.byteLength) throw Error("Exposed extra data");
                }
                a[0] = -5;
                return values;
            }
        """
        body = """
            const first=f(), second=f(first);
            svg out=$([first[1].a[0],second[1].a[0]].join(","));
        """
        self.assertIn(b'out="1.25,-5"', self.compile(script, body))

    def test_large_typed_payload_stays_packed(self):
        script = """
            export function f(v) {
                if (!v) return new Uint16Array(100000).fill(65535);
                if (!(v instanceof Uint16Array) || !v.every(n => n === 65535)) throw Error("Bad view");
                return v.length;
            }
        """
        svg = self.compile(script, "svg out=$(f(f()));", limits=Limits(array=100000, allocation=2000000))
        self.assertIn(b'out="100000"', svg)

    def test_reject_lossy_results(self):
        for expression in (
            "undefined", "NaN", "Infinity", "1n", "Symbol()", "() => 0", "new Map()",
            "new Date()", "new Int16Array(2)", "[, 1]", "Object.assign([1], {extra: true})",
            "new Float32Array([0, NaN])", "new Float64Array([-Infinity])",
            "new Float32Array([1e100])", "new DataView(new ArrayBuffer(8))",
            "Object.setPrototypeOf(new Int32Array(2), Uint32Array.prototype)",
            "Object.defineProperty(new Uint16Array(2), 'byteOffset', {get(){throw Error('read')}})",
            "({[Symbol()]: 2})", "({['__proto__']: 0})", "({get then(){throw Error('read')}})",
            "Object.defineProperty({}, 'hidden', {value: 1})",
            "new Proxy({}, {})", "(()=>{const x={}; x.x=x; return x;})()",
        ):
            with self.subTest(expression=expression):
                error = self.failure(f"export function f() {{ return {expression}; }}")
                self.assertNotIn(": read", str(error))

    def test_result_budgets(self):
        for metric, expression in (("export_bytes", "[Buffer.alloc(2), Buffer.alloc(2)]"),
                                   ("export_bytes", "[Buffer.alloc(2), new Uint16Array(1)]"),
                                   ("array", "new Float32Array(4)"),
                                   ("array", "[1,2,3,4]"), ("string", "'😀😀'")):
            with self.subTest(metric=metric):
                error = self.failure(f"export function f() {{ return {expression}; }}",
                                     code="E_BUDGET", limits=Limits(**{metric: 3}))
                self.assertEqual(error.details["budget"]["metric"], metric)

    def test_unexpected_exit(self):
        self.failure("export function f() { process.exit(1); }")

    def test_cancellation_interrupts_and_reaps_blocked_worker(self):
        flag = self.path.with_name("ready")
        for body in ("while (true) {}", "return new Promise(()=>{});"):
            with self.subTest(body=body):
                flag.unlink(missing_ok=True)
                self.failure("""
                    import {renameSync, writeFileSync} from "node:fs";
                    export function f(){
                        const temp = new URL("./worker.pid", import.meta.url);
                        writeFileSync(temp, String(process.pid));
                        renameSync(temp, new URL("./ready", import.meta.url));
                """ + body + "}", code="E_BUDGET", cancel=flag.exists)
                if os.name == "posix":
                    pid = int(flag.read_text(encoding="ascii"))
                    with self.assertRaises(ProcessLookupError):
                        os.kill(pid, 0)
