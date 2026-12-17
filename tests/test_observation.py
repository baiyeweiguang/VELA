"""Read-only observations at VELA expansion boundaries."""

import unittest
from dataclasses import FrozenInstanceError
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, Expansion, VelaError, compile_svg
from vela.incremental import IncrementalCompiler

from .test_motion import BACKENDS
from .test_svg_reuse import PORTABLE, TILES


CUES = """!vela 0.5;
macro parent(){
  !timeline $([.1,.15,.3]) {
    for(let i=0;i<2;i++){g{cue(i);}}
  }
}
macro cue(k){
  k++;
  circle $k 20 6 {animate r values=$((t,i)=>k+i);}
  !sound 1ms $(s=>.1);
}
svg{parent();}"""


class ObservationTests(unittest.TestCase):
    def test_nested_scopes(self):
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                rows = []
                vm = Compiler(CUES, backend=backend, observe=rows.append)
                vm.compile()
                self.assertEqual([r.name for r in rows], ["cue", None, "cue", None, "parent"])
                self.assertEqual(len(set(r.id for r in rows)), len(rows))
                parent = rows[-1]
                self.assertIsNone(parent.timeline)
                self.assertIsNone(parent.parent)
                for i, (cue, loop) in enumerate(zip(rows[::2], rows[1::2])):
                    self.assertIsInstance(cue, Expansion)
                    self.assertEqual(cue.args, {"k": i})
                    self.assertEqual(cue.parent.id, loop.id)
                    self.assertEqual(cue.parent.args, {"i": i})
                    self.assertEqual(loop.index, i)
                    self.assertEqual(loop.parent.id, parent.id)
                    self.assertEqual(cue.timeline.times, (0, .25, 1))
                    self.assertEqual(cue.timeline.defaults["begin"], "0.1")
                    circle, = cue.nodes
                    self.assertIs(circle, parent.nodes[i].children[0])
                    self.assertEqual(circle.attributes["cx"], str(i + 1))
                    self.assertEqual(circle.children[0].attributes["begin"], "0.1")
                    tone, = cue.sounds
                    self.assertIs(tone, parent.sounds[i])
                    self.assertEqual(tone.index, i)
                    self.assertEqual((tone.start_frame, tone.frames, tone.sample_rate), (4800, 48, 48000))
                    self.assertEqual(tone.source["offset"], CUES.index("!sound"))
                    self.assertTrue(tone.sampled)

    def test_read_only_even_after_the_document_changes(self):
        rows = []
        vm = Compiler(CUES, observe={"cue": rows.append})
        vm.compile()
        first, second = rows
        circle, = first.nodes
        self.assertEqual(second.parent.index, 1)
        for mapping in (first.args, first.source, first.definition, first.parent.args, first.timeline.defaults,
                        circle.attributes, circle.source, first.sounds[0].source):
            with self.assertRaises(TypeError):
                mapping["x"] = 2
        with self.assertRaises(FrozenInstanceError):
            circle.name = "rect"
        vm.document.nodes[0].children[0].children[0].attributes.clear()
        self.assertEqual(circle.attributes["cx"], "1")

    def test_select_iterations_and_preserve_control_flow(self):
        source = """!vela 0.5;
        function f(){for(let j=0;j<5;j++){}}
        macro draw(){
          f();
          for(let i=0;i<4;i++){
            if(i===0){continue;}
            if(i===2){return;}
            text { !pi label "title"; !text "word"; }
          }
        }
        svg{draw();}"""
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                rows = []
                compile_svg(source, backend=backend, observe={None: rows.append})
                self.assertEqual([r.index for r in rows], [0, 1, 2])
                self.assertEqual([len(r.nodes) for r in rows], [0, 1, 0])
                self.assertEqual(rows[1].parent.name, "draw")
                instruction, literal = rows[1].nodes[0].children
                self.assertEqual((instruction.name, instruction.target, instruction.value), ("!pi", "label", "title"))
                self.assertEqual((literal.name, literal.value), ("!text", "word"))

    def test_imported_definition_and_call_site(self):
        source = """!vela 0.5;
        import {draw as left} from "./a.vela";
        import {draw as right} from "./b.vela";
        svg{left();right();}"""
        lib = "!vela 0.5;\nexport macro draw(){circle 0 0 1;}"
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                rows, others = [], []
                compile_svg(source, modules={"a.vela": lib, "b.vela": lib}, backend=backend,
                            observe={("b.vela", "draw"): rows.append, "draw": others.append})
                row, = rows
                other, = others
                self.assertEqual((row.source["file"], row.source["line"]), ("main.vela", 4))
                self.assertEqual(other.definition["file"], "a.vela")
                self.assertEqual(row.definition["offset"], lib.index("macro"))
                node, = row.nodes
                self.assertEqual((node.source["file"], node.source["offset"]), ("b.vela", lib.index("circle")))

    def test_no_extra_execution_or_manifest_changes(self):
        source = """!vela 0.5;
        macro cue(data){
          let x=0;
          !sound 1ms $(s=>(x+=.001));
          circle $x $(Math.random()) 2;
        }
        svg{cue([1]);}"""
        for backend in BACKENDS:
            for svg_only in (False, True):
                with self.subTest(backend=backend, svg_only=svg_only):
                    rows = []
                    vm = Compiler(source, backend=backend, seed=42, observe=rows.append)
                    control = Compiler(source, backend=backend, seed=42)
                    actual = vm.compile(svg_only=svg_only)
                    expected = control.compile(svg_only=svg_only)
                    self.assertEqual(actual, expected)
                    self.assertEqual(vm.audio, control.audio)
                    self.assertEqual(vm.manifest(actual), control.manifest(expected))
                    row, = rows
                    self.assertEqual(row.args, {})
                    self.assertAlmostEqual(float(row.nodes[0].attributes["cx"]), .048)

    def test_skipped_audio_and_late_failure(self):
        source = "!vela 0.5;macro cue(){!sound 1ms $(s=>1.2);}svg{cue();}"
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                rows = []
                compile_svg(source, observe=rows.append, backend=backend)
                self.assertFalse(rows[0].sounds[0].sampled)
                self.assertEqual(rows[0].nodes, ())
                with self.assertRaises(VelaError) as cm:
                    Compiler(source, observe=rows.append, backend=backend).compile()
                self.assertEqual(cm.exception.code, "E_AUDIO_CLIP")
                self.assertTrue(rows[1].sounds[0].sampled)

    def test_before_svg_sharing(self):
        rows = []
        svg = compile_svg(TILES, observe={"paint": rows.append}, **PORTABLE)
        self.assertIn(b"<use", svg)
        self.assertEqual(len(rows), 80)
        self.assertTrue(all(row.nodes[0].children[0].name == "circle" for row in rows))

    def test_plane_content_and_projection(self):
        source = """!vela 0.5;
        macro ink(){rect 0 0 10 10;}
        macro mark(){
          point 0 0 0 r=1;
          plane -1 -1 0 2 2 viewBox="0 0 10 10"{ ink(); }
        }
        macro view(){!space3d {mark();}}
        svg "0 0 100 100" {view();}"""
        rows = []
        compile_svg(source, observe=rows.append)
        ink, mark, view = rows
        self.assertEqual(ink.nodes[0].name, "rect")
        self.assertIsNone(mark.nodes)
        self.assertTrue(view.nodes)
        self.assertEqual(ink.parent.id, mark.id)
        self.assertEqual(mark.parent.id, view.id)

    def test_warm_cache_still_observes_every_expansion(self):
        source = """!vela 0.5;macro dot(x){g {circle $x 1 2;}}
        svg{for(let i=0;i<3;i++){dot(i);}}"""
        for backend in BACKENDS:
            with self.subTest(backend=backend), TemporaryDirectory() as tmp:
                warm = IncrementalCompiler(source, Path(tmp), backend=backend)
                warm.compile()
                warm.store.commit()
                old = IncrementalCompiler(source, Path(tmp), backend=backend)
                expected = old.compile()
                self.assertEqual(old.store.stats["macro_hits"], 3)
                rows, direct = [], []
                observed = IncrementalCompiler(source, Path(tmp), backend=backend, observe=rows.append)
                self.assertEqual(observed.compile(), expected)
                Compiler(source, backend=backend, observe=direct.append).compile()
                self.assertEqual(rows, direct)
                self.assertEqual(len(rows), 6)

    def test_invalid_observer_and_callback_failure(self):
        for observe in (1, {3: print}, {"cue": 2}, {("cue", 2): print}):
            with self.assertRaises(TypeError):
                Compiler(CUES, observe=observe)

        def stop(row):
            raise RuntimeError("stop observing")

        for backend in BACKENDS:
            with self.assertRaisesRegex(RuntimeError, "stop observing"):
                compile_svg(CUES, observe=stop, backend=backend)
