"""Iteration context at the boundary between both VMs and the visual sink."""

import unittest
from unittest.mock import patch

from vela import Compiler
from vela.compiler import Sink
from vela.preview import SourceMap

from .test_motion import BACKENDS


class LoopTraceTests(unittest.TestCase):
    def trace(self, source, backend):
        vm = Compiler(source, backend=backend)
        svg = vm.compile()
        mapping = SourceMap(vm)
        contexts = [
            [(loop["offset"], loop["index"], loop["bindings"]) for loop in mapping.summary(i).get("loops", ())]
            for i in range(len(mapping.nodes))
        ]
        # Earlier native engines still compile the same SVG without the hook.
        supported = backend == "python" or vm.vm["capabilities"]["loop_context"]
        return svg, contexts, supported

    @unittest.skipUnless("cpp" in BACKENDS, "optional computation VM")
    def test_native_loop_accepts_older_sink(self):
        source = "!vela 0.5; svg {for(let i=0;i<2;i++){circle $i 0 1;}}"
        expected = Compiler(source, backend="python").compile()
        with patch.object(Sink, "iteration", None):
            self.assertEqual(Compiler(source, backend="cpp").compile(), expected)

    def test_nested_loops_snapshot_bindings_on_entry(self):
        source = """!vela 0.5;
        svg {
          for(let i=2;i<6;i+=2){
            for(const [x,y] of [[5,6],[7,8],[9,10]]){
              if(x===5){continue;}
              circle $x $y $i;
              break;
            }
          }
        }"""
        outer, inner = source.index("for(let"), source.index("for(const")
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                svg, contexts, supported = self.trace(source, backend)
                self.assertEqual(svg.count(b"<circle "), 2)
                expected = [
                    [],
                    [(outer, 0, {"i": 2}), (inner, 1, {"x": 7, "y": 8})],
                    [(outer, 1, {"i": 4}), (inner, 1, {"x": 7, "y": 8})],
                ]
                self.assertEqual(contexts, expected if supported else [[], [], []])

    def test_only_entered_visual_iterations(self):
        source = """!vela 0.5;
        function n(){let j=0;while(j<2){j++;}return j;}
        svg {
          let i=n();
          while(i>0){circle $(i--) 1 1;}
          do {rect 0 0 1 1;} while(false);
          for(const x of []){g;}
        }"""
        at = source.index("while(i")
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                _, contexts, supported = self.trace(source, backend)
                expected = [[], [(at, 0, {})], [(at, 1, {})], [(source.index("do {"), 0, {})]]
                self.assertEqual(contexts, expected if supported else [[], [], [], []])
