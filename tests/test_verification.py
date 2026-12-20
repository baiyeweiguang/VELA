"""Public verification interfaces and publication boundaries."""

import json
import unittest
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, VelaError, compile_media, compile_svg, export_wav, format_source
from vela.__main__ import main
from vela.incremental import IncrementalCompiler


class VerificationTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.scene = self.root / "scene.vela"

    def run_cli(self, command, *args, ok=True):
        with redirect_stderr(StringIO()) as errors:
            try:
                result = main([command, str(self.scene), *map(str, args)])
            except SystemExit as error:
                result = error.code
        self.assertEqual(result == 0, ok, errors.getvalue())
        return errors.getvalue()

    def test_inputs_and_incremental_ideal_changes(self):
        source = """!vela 0.8;
        !params (R:ℝ[1,10]=3)
        function diameter(r) {return 2*r;}
        svg{circle 0 0 $R;}
        !verify ideal {diameter(R)≤20;}"""
        for r in (3, 5, 3):
            vm = IncrementalCompiler(source, self.root, params={"R": r})
            svg = vm.compile()
            vm.store.commit()
            self.assertIn(f'r="{r}"'.encode(), svg)
            self.assertEqual(vm.manifest(svg)["verification"]["claims"][0]["status"], "proved")
        with self.assertRaises(VelaError) as err:
            IncrementalCompiler(source.replace("[1,10]", "[1,11]"), self.root).compile()
        self.assertEqual(err.exception.code, "E_VERIFY")
        with self.assertRaises(ValueError):
            Compiler(source, params={"R": float("nan")})
        with self.assertRaises(TypeError):
            Compiler(source, params={"R": True})

    def test_unknown_is_visible_and_strict_builds_refuse_it(self):
        src = "!vela 0.8;svg{}!verify artifact{wav.frames=1;}"
        with self.assertWarnsRegex(RuntimeWarning, "W_VERIFY_UNKNOWN"):
            compile_svg(src)
        self.scene.write_text(src, encoding="utf-8")
        self.assertIn("W_VERIFY_UNKNOWN", self.run_cli("build"))
        self.assertIn("E_VERIFY_UNKNOWN", self.run_cli("check", ok=False))
        self.assertIn("E_VERIFY_UNKNOWN", self.run_cli("build", "--release", ok=False))

    def test_export_verifies_delivered_bytes_before_publishing(self):
        src = "!vela 0.8;svg{!sound 1ms $(t=>.25);} !verify artifact{wav.frames=48;}"
        self.scene.write_text(src, encoding="utf-8")
        out = self.root / "scene.wav"
        media = compile_media(src)
        export_wav(media, out)
        valid = out.read_bytes()
        self.assertEqual(len(valid), 44 + 48 * 4)
        with self.assertRaises(VelaError) as err:
            export_wav(media, out, duration=.002)
        self.assertEqual(err.exception.code, "E_VERIFY")
        self.assertEqual(valid, out.read_bytes())
        self.assertIn("E_VERIFY", self.run_cli("export", "-o", out, "--duration", ".002", ok=False))
        self.assertEqual(valid, out.read_bytes())
        self.scene.write_text(src.replace("48", "96"), encoding="utf-8")
        self.run_cli("export", "-o", out, "--duration", ".002")
        self.assertEqual(out.stat().st_size, 44 + 96 * 4)

    def test_cli_manifest_and_parameter_errors(self):
        src = "!vela 0.8; !params(N:ℕ[3,9]=4) svg{} !verify{N<8;}"
        self.scene.write_text(src, encoding="utf-8")
        out = self.root / "proof.json"
        self.run_cli("check", "--param", "N=6", "--manifest", out)
        checks = json.loads(out.read_text(encoding="utf-8"))["verification"]
        self.assertEqual(checks["parameters"], {"N": 6})
        self.assertEqual(checks["claims"][0]["source"]["line"], 1)
        for arg, code in (("N=9", "E_VERIFY"), ("N=2", "E_DOMAIN"), ("X=2", "E_PARAM")):
            self.assertIn(code, self.run_cli("check", "--param", arg, ok=False))
        self.assertIn("Duplicate", self.run_cli("check", "--param", "N=3", "--param", "N=4", ok=False))

    def test_ring_and_counterexamples(self):
        source = (Path(__file__).resolve().parents[1] / "examples/verification/ring.vela").read_text(encoding="utf-8")
        vm = Compiler(format_source(source, compact=True))
        result = vm.manifest(vm.check())["verification"]["claims"]
        self.assertEqual([c["status"] for c in result], ["proved"] * 8)
        for change, params, expected in (
            (source, {"K": 64}, "radialError"),
            (source.replace("i=(N-k)%N", "i=k"), {"N": 4}, "track"),
            (source.replace("i/N+t/T", "i/N-t/T"), {"N": 4}, "centerError"),
        ):
            with self.assertRaises(VelaError) as err:
                Compiler(change, params=params).check()
            self.assertEqual(err.exception.code, "E_VERIFY")
            self.assertIn(expected, str(err.exception))
