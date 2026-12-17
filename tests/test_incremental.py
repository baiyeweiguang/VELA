"""Differential tests against a new uncached compiler for every edit."""

import json
import os
import unittest
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import AudioOptions, Compiler, Limits, VelaError
from vela.__main__ import main
from vela.incremental import IncrementalCompiler
from vela.incremental.store import ABI
from .test_audio import BACKENDS, document
from .test_space import space
from .test_uvmesh import FOLDED


class IncrementalTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def check(self, source, **options):
        options.setdefault("backend", "python")
        full = Compiler(source, **options)
        expected = full.compile()
        vm = IncrementalCompiler(source, self.root, **options)
        actual = vm.compile()
        self.assertEqual(expected, actual)
        self.assertEqual(full.audio, vm.audio)
        self.assertEqual(full.byte_count, vm.byte_count)
        a, b = full.manifest(expected), vm.manifest(actual)
        for key in ("budget_used", "origins", "inspection", "pending", "duplicates", "svg_optimization",
                    "random_position", "random_calls", "seed", "active_seed"):
            self.assertEqual(a[key], b[key], key)
        self.assertEqual(a["backend3d"]["counters"], b["backend3d"]["counters"])
        self.assertEqual(a["audio"]["events"], b["audio"]["events"])
        self.assertEqual([(w.offset, w.stack) for w in full.warnings],
                         [(w.offset, w.stack) for w in vm.warnings])
        vm.store.commit()
        return vm.store.stats

    def test_raw_text_edits(self):
        src = document("g { text {|$a|} } circle 0 0 1;")
        self.check(src)
        self.check(src.replace("$a", "$b"))
        self.check(src.replace("{|$a|}", "{=|$b|=}"))

    def test_conditional_reads_equal_outputs_and_undo(self):
        src = """!vela 0.4;
        const x=10, y=10, left=true;
        function select(){return Math.floor((left?x:y)/10);}
        const r=select();
        svg {g {circle 10 10 $r;}}"""
        self.check(src)
        self.assertEqual(self.check(src.replace("y=10", "y=40"))["function_hits"], 1)
        changed = src.replace("true", "false").replace("y=10", "y=11")
        stats = self.check(changed)
        self.assertEqual(stats["unchanged"], 1)
        self.assertEqual(stats["visual_hits"], 1)
        self.assertEqual(self.check(changed.replace("y=11", "y=20"))["visual_hits"], 0)
        self.assertEqual(self.check(src)["function_hits"], 1)

    def test_transitive_capture_and_missing_name(self):
        src = document('const a=3, f=t=>a*t, g=t=>f(t); g {circle 0 0 $(g(2));}')
        for backend in BACKENDS:
            self.check(src, backend=backend)
            self.assertFalse(self.check(src.replace('a=3', 'a=4'), backend=backend)['visual_hits'])
            missing = document('g { text { !text $(typeof present); } }')
            self.check(missing, backend=backend)
            self.check(missing.replace("svg", "const present=true;svg"), backend=backend)

    def test_per_instance_macro_and_moving_source_locations(self):
        src = """!vela 0.4;
        macro dot(x){g {use #unknown x=$x;}}
        svg {for(const x of [2,4,6]){dot(x);}}"""
        for backend in BACKENDS:
            self.check(src, backend=backend)
            moved = "// comment\n" + src.replace("2,4,6", "2,45,6").replace("use", "  use")
            self.assertEqual(self.check(moved, backend=backend)["macro_hits"], 2)

    def test_writes_identity_and_aliasing(self):
        cases = [
            'let a=0; g {circle $(++a) 0 1;} circle $a 0 1;',
            'const a=[0], b=a; g {circle $(++a[0]) 0 1;} circle $(b[0]) 0 1;',
            'const a=[1]; function f(){return a;} const b=f(); b[0]=4; circle $(a[0]) 0 1;',
            'const x=[1], y=[1], list=[x,y]; g{list.reverse();} circle $(list[0]===x?1:2) 0 1;',
            'const x={}, y=[]; for(let i=0;i<2;i++){y.push(x);} circle $(y[0]===x?1:2) 0 1;',
            'const x=[1],y=x; g{circle $(x===y?1:2) 0 1;}',
            'const x=[1],y=[1]; g{circle $(x===y?1:2) 0 1;}',
            'const t=[1,2].values(); g {circle $(t.next().value) 0 1;} circle $(t.next().value) 0 1;',
        ]
        for body in cases:
            with self.subTest(body=body):
                self.check(document(body))
                self.check(document(body))

    def test_loop_fills_fresh_arrays_and_keeps_aliases(self):
        src = """!vela 0.4; const a=[], b=a;
        for(let i=0;i<24;i++){a.push([i,2*i]);}
        svg {polyline $b;}"""
        self.check(src)
        self.assertEqual(self.check(src)["loop_hits"], 1)
        self.check(src.replace("2*i", "3*i"))

    def test_replay_loop_state_visible_to_closures(self):
        src = """!vela 0.4;
        let a=1,b=2;
        const values=[], read=()=>a+b;
        for(let i=0;i<12;i++){const next=a+b; a=b; b=next; values.push([i,a]);}
        svg {polyline $values; circle $(read()) 0 5;}"""
        self.check(src)
        self.assertEqual(self.check(src.replace("0 5;", "0 6;"))["loop_hits"], 1)
        self.assertFalse(self.check(src.replace("b=2", "b=3"))["loop_hits"])
        alias = """!vela 0.4; let result=0; const xs=[1];
        for(let i=0;i<2;i++){result=xs;}
        result[0]=4;
        svg {circle $(xs[0]) 1 2;}"""
        self.check(alias)
        self.assertFalse(self.check(alias)["loop_hits"])

    def test_nonuniform_key_times_change_one_track(self):
        src = document("""g {circle 0 0 3;}
            !timeline keyTimes=$([0,.2,.2,1]) dur=2s {
              g {animate x values=$(t=>t*t);}
            }""")
        for backend in BACKENDS:
            self.check(src, backend=backend)
            stats = self.check(src.replace(".2,.2", ".3,.7"), backend=backend)
            self.assertEqual(stats["visual_hits"], 1)

    def test_random_stream_consumption_and_reset(self):
        src = document("g {circle $(Math.random()) 1 2;} circle $(Math.random()) 1 2;")
        for backend in BACKENDS:
            self.check(src, backend=backend, seed=2)
            self.assertEqual(self.check(src, backend=backend, seed=2)["visual_hits"], 1)
            self.assertFalse(self.check(src, backend=backend, seed=3)["visual_hits"])
            reset = src.replace("g {circle", "g {!seed 777;circle")
            self.check(reset, backend=backend, seed=3)
            self.assertEqual(self.check(reset, backend=backend, seed=3)["visual_hits"], 1)
        with patch("vela.vm.runtime.secrets.randbits", return_value=77):
            self.check(src)
            self.assertFalse(self.check(src)["visual_hits"])

    def test_audio_tracks_schedule_and_capture(self):
        src = document("""const level=.08, helper=x=>level*x;
            const wave=(s,n)=>[helper(s),helper(n%4)];
            !sound 1 4ms $wave; !sound 2 4ms $wave begin=.1;""")
        for backend in BACKENDS:
            opts = dict(backend=backend, optimization=1)
            self.check(src, **opts)
            moved = src.replace("begin=.1", "begin=.2" if backend == "python" else "begin=.3")
            stats = self.check(moved, **opts)
            self.assertEqual(stats["pcm_hits"], 2)
            self.assertGreater(stats["mix_hits"], 0)
            self.assertGreater(stats["mix_stores"], 0)
            self.check(moved, audio=AudioOptions(tracks=(2,)), **opts)
            self.check(moved, audio=AudioOptions(44100), **opts)
            self.check(moved.replace(".08", ".12"), **opts)

    def test_stateful_audio_is_never_skipped(self):
        src = document("""let v=0; const tone=s=>{v+=.001;return v;};
            g { !sound 1ms $tone; circle $v 0 1; } circle $v 0 1;""")
        for backend in BACKENDS:
            self.check(src, backend=backend)
            self.assertEqual(self.check(src, backend=backend)["pcm_hits"], 0)

    def test_mdct_snapshot_and_clip(self):
        src = document("""const data=[[48000,16,2],[0,-30,[[0,[1,1,2]]]]];
            const tone=mdct(data); data[1][1]=-60; !sound 1ms $tone;""", imports="mdct")
        self.check(src)
        self.assertEqual(self.check(src)["mdct_hits"], 1)
        self.assertFalse(self.check(src.replace("-30", "-40"))["mdct_hits"])
        hot = document("!sound 1ms $(s=>1.5);")
        for _ in range(2):
            self.check(hot, audio=AudioOptions(clip="hard"))
        with self.assertRaises(VelaError) as exc:
            IncrementalCompiler(hot, self.root).compile()
        self.assertEqual(exc.exception.code, "E_AUDIO_CLIP")

    def test_time_marks_invalidate_motion_only(self):
        src = document("""const ts=[0,.001,.004];
            !timeline $ts {g {animate x values=$(t=>t*t);}}
            !sound $ts $(s=>s);""")
        self.check(src)
        stats = self.check(src.replace(".001", ".003"))
        self.assertEqual(stats["visual_hits"], 0)
        self.assertEqual(stats["pcm_hits"], 1)
        with self.assertRaises(VelaError):
            IncrementalCompiler(src.replace(".001", ".005"), self.root).compile()

    def test_mapped_values_observe_marks_with_identical_normalized_times(self):
        # Both middle marks normalize to the same binary64 key, but the cut moves.
        src = document("""const ts=[0,0.11,12];
            !timeline $ts {
                g {animate opacity calcMode=discrete values=$(ts.map(s=>s<0.11000000000000001?0:1));}
            }""")
        changed = src.replace("0.11,", "0.11000000000000001,")
        for backend in BACKENDS:
            self.check(src, backend=backend)
            self.assertEqual(self.check(src, backend=backend)["visual_hits"], 1)
            self.assertFalse(self.check(changed, backend=backend)["visual_hits"])
            self.assertEqual(self.check(changed, backend=backend)["visual_hits"], 1)

    def test_projection_replay_and_camera_changes(self):
        src = space("!orbit samples=5; line -1 1 0 1 1 0;")
        for backend in BACKENDS:
            opts = dict(backend=backend, optimization=1, backend3d=backend)
            self.check(src, **opts)
            self.assertEqual(self.check("   " + src, **opts)["projection_hits"], 1)
            self.assertFalse(self.check(src.replace("samples=5", "samples=6"), **opts)["projection_hits"])
            self.check(space(FOLDED), **opts)
            self.assertEqual(self.check("// x\n" + space(FOLDED), **opts)["projection_hits"], 1)
            self.check(space(FOLDED.replace("fill=red", "fill=black")), **opts)

    def test_projected_overlay_tracks_the_current_camera(self):
        src = """!vela 0.4; svg "0 0 100 100" {
            !space3d { !camera 0 0 10; !intrinsic 80 80; }
            g { circle $(camera.project([1,0,0])[0]) 50 2; }
        }"""
        for backend in BACKENDS:
            self.check(src, backend=backend)
            self.assertEqual(self.check(src, backend=backend)["visual_hits"], 1)
            moved = src.replace("!camera 0 0 10", "!camera 0 0 20")
            self.assertEqual(self.check(moved, backend=backend)["visual_hits"], 0)

    def test_nested_transforms_and_mutable_captures(self):
        src = document("""
            let x=0;
            const step=()=>{x+=1;return x;};
            macro marker() {
              const p=getCTM()*[1,0];
              circle $(step()+p[0]) $(p[1]) 1;
            }
            g transform="translate(10 5)" {g {marker();}}
            circle $x 1 2;
        """)
        for backend in BACKENDS:
            self.check(src, backend=backend)
            self.check(src, backend=backend)
            self.check(src.replace("10 5", "20 4"), backend=backend)

    def test_replay_still_validates_references_and_remaining_budget(self):
        src = document('defs {circle 1 2 3 id=dot;} g {use #dot;}')
        self.check(src)
        changed = src.replace("id=dot", "id=other")
        with self.assertRaises(VelaError) as problem:
            IncrementalCompiler(changed, self.root, strict_refs=True).compile()
        self.assertEqual(problem.exception.offset, changed.index("#dot"))
        limits = Limits(nodes=5)
        self.check(src, limits=limits)
        changed = src.replace("defs {", "circle 0 1 2; defs {")
        for cls, args in [(Compiler, ()), (IncrementalCompiler, (self.root,))]:
            with self.assertRaises(VelaError) as exc:
                cls(changed, *args, limits=limits).compile()
            self.assertEqual(exc.exception.code, "E_BUDGET")
            self.assertEqual(exc.exception.offset, changed.index("use"))

    def test_corrupt_graph_product_and_cross_budget(self):
        src = document('g {circle 1 2 3;}')
        self.check(src)
        obj = next((self.root / "objects").iterdir())
        obj.write_bytes(b"bad")
        self.assertTrue(self.check(src)["invalid"])
        index = self.root / "dep-graph.bin"
        index.write_bytes(b"truncated")
        self.assertFalse(self.check(src)["visual_hits"])
        with patch("vela.incremental.store.ABI", [*ABI, "next"]):
            self.assertFalse(self.check(src)["visual_hits"])
        with self.assertRaises(VelaError) as exc:
            IncrementalCompiler(src, self.root, limits=Limits(nodes=1)).compile()
        self.assertEqual(exc.exception.code, "E_BUDGET")


class BuildTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        self.src = Path("test.vela")
        self.src.write_text(document("g {circle 1 2 3;} !sound 1ms $(s=>.1);"))

    def build(self, *extra, expected=0):
        with redirect_stderr(StringIO()) as stderr:
            result = main(["build", str(self.src), "--stats", *extra])
        self.assertEqual(result, expected, stderr.getvalue())
        return json.loads(stderr.getvalue()) if not expected else None

    def test_directory_layout_and_release(self):
        self.build("--release")
        self.assertEqual({p.name for p in Path.cwd().iterdir()}, {"test.vela", "build", "release"})
        self.assertEqual({p.name for p in Path("release").iterdir()}, {"test.svg", "test.wav"})
        self.assertEqual(list(Path("build").iterdir()), [Path("build/test")])
        self.assertEqual({p.name for p in Path("build/test").iterdir()},
                         {"dep-graph.bin", "objects", "vela-products.json", "release.map.json"})
        self.assertGreater(self.build("--release")["wav_hits"], 0)
        self.build()
        self.assertGreater(self.build()["pcm_hits"], 0)
        self.assertEqual({p.name for p in Path("build").iterdir()}, {"test", "test.svg", "test.wav"})
        self.assertEqual(main(["clean"]), 0)
        self.assertEqual(list(Path(".").iterdir()), [self.src])

    def test_no_cache_and_clean(self):
        self.build()
        svg, wav = Path("build/test.svg"), Path("build/test.wav")
        index = Path("build/test/dep-graph.bin")
        before = (svg.read_bytes(), wav.read_bytes(), index.read_bytes())
        self.assertTrue(self.build("--no-cache")["disabled"])
        self.assertEqual(before, (svg.read_bytes(), wav.read_bytes(), index.read_bytes()))
        self.build("--release")
        Path("build/other.svg").write_text("unrelated")
        Path("release/test.svg").write_text("edited")
        self.src.write_text(document("circle 1 2 3;"))
        self.build()
        self.assertFalse(wav.exists())
        self.assertEqual(main(["clean"]), 0)
        self.assertFalse(svg.exists())
        self.assertFalse(Path("build/test").exists())
        self.assertTrue(Path("build/other.svg").exists())
        self.assertEqual(Path("release/test.svg").read_text(), "edited")

    def test_errors_do_not_publish_cache_or_outputs(self):
        self.build()

        def snapshot():
            return {p: p.read_bytes() for p in Path("build").rglob("*") if p.is_file()}

        old = snapshot()
        self.src.write_text(document("g {circle 7 8 9;} !sound 1ms $(s=>2);"))
        self.build(expected=1)
        self.assertEqual(old, snapshot())
        self.src.write_text(document("g {circle 1 2 5;}"))
        self.build("--max-export-bytes", "2", expected=1)
        self.build("--manifest", "build/test/dep-graph.bin", expected=2)
        self.assertEqual(old, snapshot())

    def test_unrelated_objects_are_preserved(self):
        self.build()
        other = Path("build/test/objects", "0" * 64)
        other.write_text("unrelated")
        self.build()
        self.assertEqual(main(["clean"]), 0)
        self.assertEqual(other.read_text(), "unrelated")
        self.assertEqual(list(other.parent.iterdir()), [other])

    def test_build_does_not_follow_output_symlinks(self):
        folder = Path("external")
        folder.mkdir()
        try:
            Path("build").symlink_to(folder, target_is_directory=True)
        except OSError as exc:
            self.skipTest(str(exc))
        self.build(expected=2)
        self.assertFalse(list(folder.iterdir()))

    def test_entry_names_and_standalone_svg_build(self):
        with redirect_stderr(StringIO()):
            self.assertEqual(main(["build", str(self.src), "-o", "x.svg"]), 0)
        self.assertFalse(Path("build").exists())
        for directory in ("a", "b"):
            Path(directory).mkdir()
            self.src = Path(directory, "test.vela")
            self.src.write_text(document("g{circle 2 3 4;}"))
            self.build()
            self.assertTrue(Path("build", directory, "test.svg").exists())
            self.assertTrue(Path("build", directory, "test", "dep-graph.bin").exists())
        self.assertEqual(main(["clean"]), 0)
        self.assertFalse(Path("build").exists())
        self.assertTrue(Path("x.svg").exists())

    def test_alternate_spelling_of_project_root(self):
        # Model a working directory with a different spelling (e.g. a Windows
        # short name) without requiring symlink privileges on the runner.
        Path("src").mkdir()
        self.src = self.src.rename("src/test.vela")
        alias = Path.cwd() / "src" / ".."
        with patch.object(Path, "cwd", return_value=alias):
            self.build()
            self.build("--release")
        self.assertTrue(Path("build/src/test.svg").is_file())
        self.assertTrue(Path("build/src/test/dep-graph.bin").is_file())
        self.assertTrue(Path("release/src/test.wav").is_file())
