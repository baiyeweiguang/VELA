"""Whole-scene checks for shared mesh motion, independent of the reducer example."""

import unittest
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, compile_svg
from vela.incremental import IncrementalCompiler


def tiles(motion="translate(${i * 4 + t*t*6} ${4*t} 0)", *,
          camera='eye="0 0 50" mode=ortho fx=10 fy=8', count=6,
          clock="dur=3s samples=16", attrs="", extra=""):
    return f"""!vela 0.7;
    svg "0 0 500 240" {{
      !timeline {clock} {{
        !space3d {camera} {{
          for(let i=0;i<{count};i++) {{
            mesh $([[-15,1,0],[-12,1,0],[-12,4,0],[-15,4,0]]) $([[0,1,2,3]])
              transform=$(t=>`{motion}`) fill=#246189 {attrs};
            {extra}
          }}
        }}
      }}
    }}"""


def groups(svg):
    return [n for n in ET.fromstring(svg).findall("{*}g")
            if n.find("{*}animateTransform") is not None]


class SharedTranslation(unittest.TestCase):
    def test_diagonal_motion_with_distinct_origins_and_uneven_clock(self):
        source = tiles(clock="$([1,1.25,2,2.5,3]) repeatCount=3")
        svg = compile_svg(source, optimization=2, strict_svg=True, jobs=1)
        self.assertEqual(svg, compile_svg(source, optimization=2, jobs=4))
        for level in [0, 1]:
            old = compile_svg(source, optimization=level)
            self.assertFalse(groups(old))
            self.assertLess(len(svg), len(old))
        group, = groups(svg)
        anim = group.find("{*}animateTransform")
        self.assertEqual(anim.get("type"), "translate")
        self.assertEqual(anim.get("begin"), "1")
        self.assertEqual(anim.get("dur"), "2")
        self.assertEqual(anim.get("repeatCount"), "3")
        self.assertEqual(list(map(float, anim.get("keyTimes").split(";"))), [0, .125, .5, .75, 1])
        self.assertEqual(anim.get("values").split(";")[2:], ["15 -16", "33.75 -24", "60 -32"])
        self.assertEqual(len(group.findall("{*}path")), 6)

    def test_oblique_axis_and_separate_motion_runs(self):
        source = tiles("translate(${4*i} 0 ${(i<3?1:-1)*t*t*5})",
                       camera='eye="30 0 40" mode=ortho fx=10 fy=10')
        runs = groups(compile_svg(source, optimization=2, strict_svg=True))
        self.assertEqual([len(g.findall("{*}path")) for g in runs], [3, 3])
        self.assertEqual([g[0].get("values").split(";")[-1] for g in runs],
                         ["-30 0", "30 0"])

    def test_boundaries_and_unprofitable_candidates(self):
        for source in [
            tiles(camera='eye="0 0 50" fx=400 fy=400'),
            tiles(camera='eye=$(t=>[t,0,50]) mode=ortho fx=10 fy=8'),
            tiles("translate(${i*4} 0 0) rotateZ(${20*t})"),
            tiles(attrs='id=$("tile"+i)'),
            tiles(clock="$([0,1,1,2])"),
            tiles(count=1),
            tiles("translate(${4*i+6*t} 0 0)", count=2, clock="dur=2s samples=100"),
            tiles(extra='rect $(i*4-15) -4 0 2 1 fill=blue;'),
        ]:
            with self.subTest(source=source):
                self.assertFalse(groups(compile_svg(source, optimization=2, strict_svg=True)))

    def test_projection_cache_and_expansion_metadata(self):
        with TemporaryDirectory() as directory:
            for prefix in ["", "// shifted positions\n"]:
                source = prefix + tiles()
                cached = IncrementalCompiler(source, directory, optimization=2)
                fresh = Compiler(source, optimization=2)
                svg = cached.compile()
                self.assertEqual(svg, fresh.compile())
                cached.store.commit()
                if prefix:
                    self.assertEqual(cached.store.stats["projection_hits"], 1)
                m = cached.manifest(svg)
                ref = fresh.manifest(svg)
                for key in ("origins", "inspection", "svg_optimization", "budget_used"):
                    self.assertEqual(m[key], ref[key])
                instances = [frame for node, frame in zip(m["origins"], m["inspection"]["elements"])
                             if node["name"] == "path"]
                self.assertEqual(len(set(instances)), 6)
