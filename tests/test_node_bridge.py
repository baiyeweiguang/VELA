"""Low-level tests for the Node worker lifetime and value boundary."""

import math
import os
import shutil
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Limits, VelaError
from vela.javascript import NodeBridge
from vela.vm.binary import Bytes
from vela.vm.runtime import Runtime
from vela.vm.values import UNDEFINED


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
        with patch("subprocess.Popen") as launch:
            for executable in (None, False, "", "node", Path("./node")):
                with self.subTest(path=executable), self.assertRaisesRegex(VelaError, "absolute"):
                    NodeBridge(Runtime(), executable)
            launch.assert_not_called()
        with TemporaryDirectory() as folder:
            bridge = NodeBridge(Runtime(), Path(folder, "missing-node"))
            with self.assertRaises(VelaError) as error:
                bridge.link("npm:unused", str(Path(folder, "main.vela")), ["f"], 10)
            self.assertEqual(error.exception.offset, 10)
            self.assertEqual(error.exception.code, "E_NODE")
            bridge.close()

    def test_unsupported_arguments_never_reach_node(self):
        cycle = []
        cycle.append({"c": cycle})
        invalid = (UNDEFINED, object(), math.nan, math.inf, -math.inf, cycle,
                   {"__proto__": {}}, {5: "number key"}, bytearray(b"xx"), Runtime().globals,
                   {"😀": True, "\ud83d\ude00": False})
        with patch("subprocess.Popen") as launch:
            for value in invalid:
                with self.subTest(value=type(value).__name__), self.assertRaises(VelaError) as error:
                    NodeBridge(Runtime(), Path(__file__).resolve()).call("f", [value], 42)
                self.assertEqual(error.exception.offset, 42)
                self.assertEqual(error.exception.code, "E_NODE")
            launch.assert_not_called()

    def test_transfer_caps_apply_to_expanded_values(self):
        text = "非" * 40
        with (
            patch("vela.javascript.codec.MAX_METADATA", 128),
            patch("vela.javascript.codec.MAX_BINARY", 4),
            patch("subprocess.Popen") as launch,
        ):
            for args in ([text] * 4, [text], [b"123", b"45"]):
                with self.subTest(args=args), self.assertRaisesRegex(VelaError, "size limit"):
                    NodeBridge(Runtime(), Path(__file__).resolve()).call("f", args, 1)
            launch.assert_not_called()

    def test_input_budgets(self):
        cases = [
            ("export_bytes", [b"012", b"34"], 4),
            ("steps", [], 0),
            ("allocation", [b"01234"], 4),
            ("array", [[None, None]], 1),
            ("string", ["😀"], 1),
            ("depth", [[[]]], 1),
        ]
        with patch("subprocess.Popen") as launch:
            for metric, args, limit in cases:
                vm = Runtime(limits=Limits(**{metric: limit}))
                with self.subTest(metric=metric), self.assertRaises(VelaError) as error:
                    NodeBridge(vm, Path(__file__).resolve()).call("f", args, 123)
                self.assertEqual(error.exception.details["budget"]["metric"], metric)
                self.assertEqual(error.exception.offset, 123)
            launch.assert_not_called()


@unittest.skipUnless(NODE, "requires Node.js with module.registerHooks")
class WorkerTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name, "module #一.mjs")
        self.parent = str(Path(folder.name, "main.vela"))

    def worker(self, source, **options):
        self.path.write_text(source, encoding="utf-8")
        bridge = NodeBridge(Runtime(**options), Path(NODE))
        self.addCleanup(bridge.close)
        token = bridge.link(str(self.path), self.parent, ["f"], 1)["f"]
        return bridge, token

    def test_binary_round_trip_order_logging_and_one_worker(self):
        # Exceed the system's socket and pipe buffers, both for frames and logs.
        source = """
            import {writeSync} from "node:fs";
            writeSync(1, Buffer.alloc(256000));
            console.error("ignored");
            let count = 0;
            export function f(x, data) {
                const view = new Uint8Array([1, 2, 3, 4]).subarray(1, 3);
                return [++count, x, Buffer.isBuffer(data), data.subarray(1), view];
            }
            export function echo(value) { return value; }
        """
        with patch.dict(os.environ, NODE_OPTIONS="--not-a-node-option"):
            bridge, token = self.worker(source)
        proc = bridge._process
        raw = Bytes(range(256)) * 8192
        value = {"text": "😀\ud800", "nested": [None, True, 1e300, -0.0],
                 "2": b"two", "1": b"one", "b": ["b", 0.0], "tail": b""}
        first = bridge.call(token, [value, raw], 10)
        self.assertEqual(first, [1.0, value, True, raw[1:], b"\x02\x03"])
        self.assertIs(type(first[0]), float)
        self.assertIs(type(first[-1]), Bytes)
        self.assertEqual(math.copysign(1, first[1]["nested"][-1]), -1)
        tokens = bridge.link(str(self.path), self.parent, ["echo", "f"], 21)
        self.assertIs(bridge._process, proc)
        self.assertEqual(bridge.call(tokens["echo"], [b""], 22), b"")
        self.assertEqual(bridge.call(tokens["f"], [None, b""], 23)[0], 2)
        bridge.close()
        bridge.close()
        self.assertIsNotNone(proc.returncode)

    def test_reject_lossy_results(self):
        for expression in (
            "undefined", "NaN", "Infinity", "1n", "Symbol()", "() => 0", "new Map()",
            "new Date()", "new Uint16Array(2)", "[, 1]", "Object.assign([1], {extra: true})",
            "({[Symbol()]: 2})", "({['__proto__']: 0})", "({get then(){throw Error('read')}})",
            "Object.defineProperty({}, 'hidden', {value: 1})",
            "new Proxy({}, {})", "(()=>{const x={}; x.x=x; return x;})()",
        ):
            with self.subTest(expression=expression):
                bridge, token = self.worker(f"export function f() {{ return {expression}; }}")
                with self.assertRaises(VelaError) as error:
                    bridge.call(token, [], 12)
                self.assertEqual(error.exception.code, "E_NODE")
                self.assertEqual(error.exception.offset, 12)
                self.assertNotIn(": read", str(error.exception))

    def test_result_budgets(self):
        for metric, expression in (("export_bytes", "[Buffer.alloc(2), Buffer.alloc(2)]"),
                                   ("array", "[1,2,3,4]"), ("string", "'😀😀'")):
            with self.subTest(metric=metric):
                bridge, token = self.worker(f"export function f() {{ return {expression}; }}",
                                            limits=Limits(**{metric: 3}))
                with self.assertRaises(VelaError) as error:
                    bridge.call(token, [], 99)
                self.assertEqual(error.exception.details["budget"]["metric"], metric)

    def test_timeout_and_exit_reap_worker(self):
        for body in ("while (true) {}", "return new Promise(()=>{});", "process.exit(1);"):
            with self.subTest(body=body):
                bridge, token = self.worker(f"export function f() {{ {body} }}")
                proc = bridge._process
                with patch("vela.javascript.bridge.TIMEOUT", 0.2), self.assertRaises(VelaError) as error:
                    bridge.call(token, [], 48)
                self.assertEqual(error.exception.code, "E_NODE")
                self.assertEqual(error.exception.offset, 48)
                self.assertIsNotNone(proc.returncode)
                if "exit" not in body:
                    self.assertIn("timed out", str(error.exception))

    def test_cancellation_interrupts_blocked_worker(self):
        flag = self.path.with_name("ready")
        bridge, token = self.worker("""
            import {writeFileSync} from "node:fs";
            export function f(){
                writeFileSync(new URL("./ready", import.meta.url), "1");
                while (true) {}
            }
        """, cancel=flag.exists)
        proc = bridge._process
        with patch("vela.javascript.bridge.TIMEOUT", 2), self.assertRaises(VelaError) as error:
            bridge.call(token, [], 68)
        self.assertEqual(error.exception.code, "E_BUDGET")
        self.assertEqual(error.exception.offset, 68)
        self.assertIsNotNone(proc.returncode)
