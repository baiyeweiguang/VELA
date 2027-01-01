"""Iteration context from the compiler and public expansion observer."""

import unittest

from vela import Compiler
from vela.preview import SourceMap


class LoopTraceTests(unittest.TestCase):
    def trace(self, source):
        vm = Compiler(source)
        svg = vm.compile()
        mapping = SourceMap(vm)
        contexts = [
            [(loop["offset"], loop["index"], loop["bindings"]) for loop in mapping.summary(i).get("loops", ())]
            for i in range(len(mapping.nodes))
        ]
        return svg, contexts

    def test_trace_with_and_without_observer(self):
        source = "vela! 0.5; svg! {for(let i=0;i<2;i++){circle! $i 0 1;}}"
        expected, contexts = self.trace(source)
        iterations = []
        actual = Compiler(source, observe=iterations.append).compile()
        self.assertEqual(actual, expected)
        self.assertEqual([e.index for e in iterations], [0, 1])
        self.assertEqual([dict(e.args) for e in iterations], [row[0][2] for row in contexts[1:]])

    def test_nested_loops_snapshot_bindings_on_entry(self):
        source = """vela! 0.5;
        svg! {
          for(let i=2;i<6;i+=2){
            for(const [x,y] of [[5,6],[7,8],[9,10]]){
              if(x===5){continue;}
              circle! $x $y $i;
              break;
            }
          }
        }"""
        outer, inner = source.index("for(let"), source.index("for(const")
        svg, contexts = self.trace(source)
        self.assertEqual(svg.count(b"<circle "), 2)
        expected = [
            [],
            [(outer, 0, {"i": 2}), (inner, 1, {"x": 7, "y": 8})],
            [(outer, 1, {"i": 4}), (inner, 1, {"x": 7, "y": 8})],
        ]
        self.assertEqual(contexts, expected)

    def test_only_entered_visual_iterations(self):
        source = """vela! 0.5;
        function n(){let j=0;while(j<2){j++;}return j;}
        svg! {
          let i=n();
          while(i>0){circle! $(i--) 1 1;}
          do {rect! 0 0 1 1;} while(false);
          for(const x of []){g!;}
        }"""
        at = source.index("while(i")
        _, contexts = self.trace(source)
        expected = [[], [(at, 0, {})], [(at, 1, {})], [(source.index("do {"), 0, {})]]
        self.assertEqual(contexts, expected)
