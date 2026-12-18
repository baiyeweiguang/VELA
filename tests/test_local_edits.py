"""A local edit should leave other instances, sampled motion and random draws intact."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.etree.ElementTree import fromstring

from vela import Compiler
from vela.incremental import IncrementalCompiler
from vela.tools.svg_diff import compare_svg

from .test_motion import BACKENDS


POND = """!vela 0.7;
const school=[
  {id:"red",x:12,color:"red"},
  {id:"gold",x:42,color:"gold"}
];
macro fish(f){
  g id=$f.id transform=$(t=>[1,0,0,1,f.x+16*t*(1-t),18]){
    ellipse 0 0 5 3 fill=$f.color opacity=$(Math.random());
  }
}
svg "0 0 80 40" {
  !timeline dur=2s samples=8 {for(const f of school){fish(f);}}
  circle $(Math.random()*80) 6 2;
}"""
MOVED = POND.replace("x:42", "x:54")
RECOLORED = MOVED.replace('color:"red"', 'color:"salmon"')


class LocalEditTests(unittest.TestCase):
    def test_motion_and_paint_changes_are_local(self):
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                docs = []
                for source in (POND, MOVED, RECOLORED):
                    vm = Compiler(source, backend=backend, seed=42, strict_svg=True, strict_refs=True)
                    docs.append(fromstring(vm.compile()))
                original, moved, recolored = docs
                motion, group = compare_svg(original, moved)["changes"]
                self.assertEqual(group["object_id"], "gold")
                self.assertEqual(group["attributes"], {
                    "transform": {"before": "matrix(1 0 0 1 42 18)", "after": "matrix(1 0 0 1 54 18)"}
                })
                self.assertEqual(motion["object_id"], "gold")
                self.assertEqual(set(motion["attributes"]), {"values"})
                self.assertEqual(motion["animation"]["before"], motion["animation"]["after"])
                keys = motion["animation"]["changed_keys"]
                self.assertEqual(len(keys), 9)
                for key in keys:
                    x, y = map(float, key["before"].split())
                    self.assertEqual(tuple(map(float, key["after"].split())), (x + 12, y))
                paint, = compare_svg(moved, recolored)["changes"]
                self.assertEqual(paint["object_id"], "red")
                self.assertEqual(paint["attributes"], {"fill": {"before": "red", "after": "salmon"}})

    def test_replaying_one_fish_matches_a_fresh_observed_build(self):
        for backend in BACKENDS:
            with self.subTest(backend=backend), TemporaryDirectory() as tmp:
                for source in (POND, MOVED, RECOLORED):
                    rows = []
                    fresh = Compiler(source, backend="rust", seed=42, observe={"fish": rows.append})
                    expected = fresh.compile()
                    self.assertEqual([r.nodes[0].attributes["id"] for r in rows], ["red", "gold"])
                    cached = IncrementalCompiler(source, Path(tmp), backend=backend, seed=42)
                    actual = cached.compile()
                    self.assertEqual(actual, expected)
                    self.assertEqual(cached.manifest(actual)["inspection"], fresh.manifest(expected)["inspection"])
                    if source != POND:
                        self.assertEqual(cached.store.stats["macro_hits"], 1)
                    cached.store.commit()
