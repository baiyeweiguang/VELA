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

    def test_step_limits_are_opt_in_and_diagnostics_reach_the_api(self):
        src = "vela! 0.9; svg!{} verify! { ∀ i:Fin(700000), i >= 0; }"
        vm = Compiler(src)
        svg = vm.compile()
        manifest = vm.manifest(svg)
        self.assertIsNone(manifest["limits"]["steps"])
        claim = manifest["verification"]["claims"][0]
        self.assertEqual(claim["status"], "proved")
        self.assertGreater(claim["evidence"]["steps"], 2_000_000)
        self.scene.write_text(src, encoding="utf-8")
        err = json.loads(self.run_cli("check", "--json-errors", "--max-verification-steps", "1M", ok=False))
        info = err["verification"]["diagnostic"]
        self.assertEqual(info["kind"], "step_limit")
        self.assertEqual(info["steps"]["limit"], 1_000_000)
        with self.assertRaises(VelaError) as failed:
            Compiler(src, max_verification_steps=15).check()
        self.assertEqual(failed.exception.details["verification"]["diagnostic"]["steps"]["limit"], 15)

    def test_inputs_and_incremental_ideal_changes(self):
        source = """vela! 0.9;
        params! (R:ℝ[1,10]=3)
        function diameter(r) {return 2*r;}
        svg!{circle! 0 0 $R;}
        verify! ideal {diameter(R)≤20;}"""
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

    def test_cached_proof_does_not_survive_a_write_through_an_import(self):
        lib = """vela! 0.9;
        const data=[1,2];
        export function values(){return data;}
        export function first(){return data[0];}"""
        src = """vela! 0.9;
        import {values, first} from "./data.vela";
        const a=values();
        svg!{} verify! ideal {first()=1;}"""

        def build(code):
            vm = IncrementalCompiler(code, self.root, modules={"data.vela": lib})
            svg = vm.compile()
            vm.store.commit()
            return vm.manifest(svg)["verification"]["claims"][0], vm.warnings

        self.assertEqual(build(src)[0]["status"], "proved")
        self.assertTrue(build(src)[0]["cached"])
        claim, warnings = build(src.replace("svg!{}", "a[0]=9; svg!{}"))
        self.assertIn("W_VERIFY_UNKNOWN", [w.code for w in warnings])
        self.assertFalse(claim["cached"])
        self.assertEqual(claim["status"], "unknown")

    def test_unknown_is_visible_and_strict_builds_refuse_it(self):
        src = "vela! 0.9;svg!{}verify! artifact{wav.frames=1;}"
        with self.assertWarnsRegex(RuntimeWarning, "W_VERIFY_UNKNOWN"):
            compile_svg(src)
        self.scene.write_text(src, encoding="utf-8")
        self.assertIn("W_VERIFY_UNKNOWN", self.run_cli("export"))
        self.assertIn("E_VERIFY_UNKNOWN", self.run_cli("check", ok=False))
        self.assertIn("E_VERIFY_UNKNOWN", self.run_cli("export", "--release", ok=False))

    def test_export_verifies_delivered_bytes_before_publishing(self):
        src = "vela! 0.9; import {pcm} from \"std:audio\";svg!{sound! $(pcm(1ms,t=>.25));} verify! artifact{wav.frames=48;}"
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
        src = "vela! 0.9; params!(N:ℕ[3,9]=4) svg!{} verify!{N<8;}"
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
            (source.replace("R=100", "R=5"), {}, "2*radius"),
            (source.replace("i=(N-k)%N", "i=k"), {"N": 4}, "track"),
            (source.replace("begin=$at", "begin=$(at+.001)"), {"N": 4}, "startFrame"),
        ):
            with self.assertRaises(VelaError) as err:
                Compiler(change, params=params).check()
            self.assertEqual(err.exception.code, "E_VERIFY")
            self.assertIn(expected, str(err.exception))

    def test_component_closure_and_unused_return_contract(self):
        src = """vela! 0.9;
        import {fade as weight} from "./lens.vela";
        params!(x:ℝ[-1,1]=.5,y:ℝ[-1,1]=.25) where {0<y<x;}
        const k=-5;
        svg! { circle! 0 0 1 opacity=$(weight(x)); }
        verify! ideal {0≤weight(x)≤1; x-y>0;}"""
        lib = """vela! 0.9;
        const k=2;
        function twice(x){return k*x;}
        export function fade(x:ℝ[0,1]):ℝ[0,1] {
          if (x<.5) {return twice(x);}
          return twice(1-x);
        }
        export function unused(x:ℝ[0,1]):ℝ[0,1] {return x;}
        verify! ideal {∀ t ∈ [0,1], 0 ≤ fade(t) ≤ 1;}"""
        vm = Compiler(src, modules={"lens.vela": lib})
        report = vm.manifest(vm.check())["verification"]
        self.assertEqual(len(report["components"]), 1)
        self.assertEqual(len([c for c in report["claims"] if "component" in c]), 3)
        broken = lib.replace("return x;", "return x+1;")
        for code in (src, broken):
            with self.assertRaises(VelaError) as err:
                Compiler(code, modules={"lens.vela": broken}).check()
            self.assertEqual(err.exception.code, "E_VERIFY")
        self.scene.write_text(lib, encoding="utf-8")
        self.run_cli("check")
        self.scene.write_text(broken, encoding="utf-8")
        self.assertIn("E_VERIFY", self.run_cli("check", ok=False))

    def test_baseline_selective_lock_and_publication(self):
        src = """vela! 0.9;
        svg! "0 0 10 10" width=10 height=10 {circle! 1 1 1 id=a fill=red; circle! 8 8 1 id=b;}
        verify! artifact {separated("a","b");}"""
        old = self.root / "old.json"
        self.scene.write_text(src, encoding="utf-8")
        self.run_cli("check", "--manifest", old)
        data = json.loads(old.read_text(encoding="utf-8"))
        lock = data["verification"]["baseline"]
        self.run_cli("check", "--baseline", old)
        painted = src.replace("red", "blue")
        self.scene.write_text(painted, encoding="utf-8")
        output = self.root / "protected.svg"
        output.write_bytes(b"old")
        self.assertIn("E_BASELINE", self.run_cli("export", "-o", output, "--baseline", old, ok=False))
        self.assertEqual(output.read_bytes(), b"old")
        subset = {k: lock[k] for k in ("version", "contracts", "geometry")}
        Compiler(painted, baseline=subset).check()
        subset["objects"] = {"b": lock["objects"]["b"]}
        Compiler(painted, baseline=subset).check()
        for code in (
            painted.replace("8 8", "7 8"),
            painted.replace("id=b", "id=b fill=red"),
            painted.split("verify!")[0],
        ):
            with self.assertRaises(VelaError) as err:
                Compiler(code, baseline=subset).check()
            self.assertEqual(err.exception.code, "E_BASELINE")
        with self.assertRaises(VelaError):
            Compiler(painted, baseline={}).check()
        self.assertIn("E_VERIFY_UNKNOWN", self.run_cli("check", "--max-verification-steps", "1", ok=False))
        with self.assertRaises(VelaError):
            Compiler(painted, max_verification_steps=1).check()

    def test_incremental_media_dependencies_and_replay(self):
        src = """vela! 0.9; import {pcm} from \"std:audio\";
        params! (f:ℝ[1,2]=1,tone:ℝ[.1,.9]=.25)
        svg! "0 0 10 10" width=10 height=10 {
          circle! $f 0 1 id=a;
          sound! $(pcm(1ms,t=>tone));
        }
        verify! {mix.preClipPeak≤1;}
        verify! artifact {@a(0).center=[f,0]; wav.peak≤1;}"""
        def build(code=src, **options):
            vm = IncrementalCompiler(code, self.root, **options)
            svg = vm.compile()
            vm.store.commit()
            result = vm.manifest(svg)["verification"]
            return result, [c["cached"] for c in result["claims"]]
        original, hits = build()
        self.assertEqual(hits, [False, False, False])
        tone, hits = build(params={"tone": .5})
        self.assertEqual(hits, [False, True, False])
        self.assertNotEqual(original["baseline"]["wav"], tone["baseline"]["wav"])
        camera, hits = build(params={"tone": .5, "f": 2})
        self.assertEqual(hits, [False, False, True])
        self.assertNotEqual(camera["baseline"]["svg"], tone["baseline"]["svg"])
        _, hits = build(baseline=original)
        self.assertEqual(hits, [False, False, False])
        with self.assertRaises(VelaError) as err:
            build(src.replace("[f,0]", "[2*f,0]"))
        self.assertEqual(err.exception.code, "E_VERIFY")

    def test_wav_baseline_applies_to_post_export_bytes(self):
        source = "vela! 0.9; import {pcm} from \"std:audio\"; svg!{sound! $(pcm(1ms,t=>.25));} verify! artifact{wav.channels=2;}"
        vm = Compiler(source)
        lock = vm.manifest(vm.compile())["verification"]["baseline"]
        del lock["svg"]
        dest = self.root / "clip.wav"
        media = compile_media(source, baseline=lock)
        export_wav(media, dest)
        original = dest.read_bytes()
        with self.assertRaises(VelaError) as e:
            export_wav(media, dest, duration=.002)
        self.assertEqual(e.exception.code, "E_BASELINE")
        self.assertEqual(dest.read_bytes(), original)
