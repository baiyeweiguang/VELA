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


def rotor(motion, count=96, attrs=""):
    # Distinct local placements following the same parent motion.
    return f"""!vela 0.7;
    svg "0 0 500 320" {{
      !timeline dur=4s samples={count} repeatCount=indefinite {{
        !space3d eye="0 0 50" mode=ortho fx=10 fy=10 {{
          for(let i=0;i<10;i++) {{
            mesh $([[4,-.65,0],[9,-.65,0],[9,.65,0],[4,.65,0]]) $([[0,1,2,3]])
              fill=#448899 {attrs} transform=$(t=>`{motion} rotateZ(${{36*i}})`);
          }}
        }}
      }}
    }}"""


class SharedSimilarity(unittest.TestCase):
    def test_unwrap_and_preserve_local_placements(self):
        source = rotor("rotateZ(${i%2 ? t*270 : 135*(t+t)})")
        svg = compile_svg(source, optimization=2, strict_svg=True)
        group, = groups(svg)
        self.assertEqual(len(group.findall("{*}path")), 10)
        self.assertEqual(group[0].get("type"), "rotate")
        values = [list(map(float, v.split())) for v in group[0].get("values").split(";")]
        self.assertEqual(values[0], [0, 250, 160])
        self.assertEqual(values[-1], [-270, 250, 160])
        self.assertTrue(all(a[0] > b[0] for a,b in zip(values,values[1:])))
        self.assertLess(len(svg), len(compile_svg(source, optimization=1)))

    def test_scale_and_composition(self):
        for motion, tags in [
            ("scale(${1+.25*t*t})", ["translate", "scale"]),
            ("translate(${t} ${2*t} 0) rotateZ(${90*t}) scale(${1+.25*t})",
             ["translate", "rotate", "translate", "scale"]),
        ]:
            with self.subTest(motion=motion):
                source = rotor(motion)
                group, = groups(compile_svg(source, optimization=2, strict_svg=True))
                anim = group.findall("{*}animateTransform")
                self.assertEqual([n.get("type") for n in anim], tags)
                self.assertTrue(all(n.get("additive")=="sum" for n in anim[1:]))
                self.assertEqual(anim[-2].get("values").split(";")[-1], "-62.5 -40")
                self.assertEqual(anim[-1].get("values").split(";")[-1], "1.25")
                if len(tags)==4:
                    self.assertEqual(anim[0].get("values").split(";")[-1], "10 -20")

    def test_incompatible_motion_or_arc_error(self):
        for source in [
            rotor("rotateX(${30*t})"),
            rotor("scale(${1+.25*t} 1 1)"),
            rotor("rotateZ(${270*t})", count=4),
            rotor("rotateZ(${i%2 ? t*90 : -90*t})"),
        ]:
            with self.subTest(source=source):
                self.assertFalse(groups(compile_svg(source, optimization=2, strict_svg=True)))
        tight = compile_svg(rotor("rotateZ(${270*t})"), optimization=2, visual_error=.0001)
        self.assertFalse(groups(tight))

    def test_scaling_does_not_scale_projected_strokes(self):
        source = rotor("scale(${1+.25*t*t})", attrs="stroke=red stroke-width=2")
        svg = compile_svg(source, optimization=2, strict_svg=True)
        filled, = groups(svg)
        self.assertEqual(len(filled.findall("{*}path")), 10)
        strokes = ET.fromstring(svg).findall("{*}path")
        self.assertEqual(len(strokes), 10)
        self.assertTrue(all(p[0].get("attributeName") == "d" for p in strokes))

    def test_shared_spin_with_different_local_origins(self):
        source = rotor("rotateZ(${60*t})").replace(
            "rotateZ(${36*i})", "rotateZ(${36*i}) translate(1 0 0)"
        )
        group, = groups(compile_svg(source, optimization=2, strict_svg=True))
        self.assertEqual([n.get("type") for n in group.findall("{*}animateTransform")],
                         ["rotate"])
        self.assertEqual(len(group.findall("{*}path")), 10)


def satellites(explicit=True, angle="60*t", samples=48):
    parent = 'g transform=$(t=>`rotateZ(${' + angle + '})`) {' if explicit else ''
    orbit = '' if explicit else 'rotateZ(${' + angle + '})'
    return f"""!vela 0.7;
    svg "0 0 500 320" {{
      !timeline dur=4s samples={samples} repeatCount=indefinite {{
        !space3d eye="0 0 50" mode=ortho fx=10 fy=10 {{
          {parent}
          for(let j=0;j<3;j++) {{
            for(let k=0;k<4;k++) {{
              mesh $([[1,-.4,0],[3,-.4,0],[3,.4,0],[1,.4,0]]) $([[0,1,2,3]])
                transform=$(t=>`{orbit} rotateZ(${{120*j}}) translate(0 10 0) rotateZ(${{90*k-180*t}})`)
                fill=#448899;
            }}
          }}
          {'}' if explicit else ''}
        }}
      }}
    }}"""


class NestedMotion(unittest.TestCase):
    def test_authored_and_inferred_orbits(self):
        for explicit in (True, False):
            source = satellites(explicit)
            svg = compile_svg(source, optimization=2, strict_svg=True, jobs=1)
            self.assertEqual(svg, compile_svg(source, optimization=2, jobs=4))
            parent, = groups(svg)
            self.assertEqual(parent[0].get("type"), "rotate")
            self.assertEqual(parent[0].get("values").split(";")[-1], "-60 250 160")
            self.assertEqual(len(parent.findall("{*}g")), 3)
            for child in parent.findall("{*}g"):
                self.assertEqual(len(child.findall("{*}path")), 4)
                self.assertIsNone(child[0].get("additive"))
                self.assertEqual(child[0].get("type"), "rotate")
                self.assertEqual(float(child[0].get("values").split(";")[-1].split()[0]), 180)
            self.assertEqual(parent[1][0].get("values").split(";")[0], "0 250 60")

    def test_unrelated_orbits_and_excess_interpolation_error(self):
        for src in [satellites(False, "(60+5*j)*t"), satellites(samples=28)]:
            runs = groups(compile_svg(src, optimization=2, projection_digits=3))
            self.assertEqual(len(runs), 3)
            self.assertTrue(all(g[0].get("type") == "translate" for g in runs))

    def test_common_translation_different_rotations(self):
        source = rotor("translate(${t*t} 0 0) rotateZ(${(i<5?90:95)*t})")
        parent, = groups(compile_svg(source, optimization=2, strict_svg=True))
        self.assertEqual(parent[0].get("type"), "translate")
        self.assertEqual(len(parent.findall("{*}g")), 2)
        for g in parent.findall("{*}g"):
            self.assertEqual(g[0].get("type"), "rotate")
            self.assertIsNone(g[0].get("additive"))

    def test_nested_projection_cache(self):
        with TemporaryDirectory() as directory:
            for prefix in ["", "// moved\n"]:
                source = prefix + satellites()
                cached = IncrementalCompiler(source, directory, optimization=2)
                fresh = Compiler(source, optimization=2)
                svg = cached.compile()
                self.assertEqual(svg, fresh.compile())
                cached.store.commit()
                if prefix:
                    self.assertEqual(cached.store.stats["projection_hits"], 1)
                m, ref = cached.manifest(svg), fresh.manifest(svg)
                for key in ("origins", "inspection", "svg_optimization", "budget_used"):
                    self.assertEqual(m[key], ref[key])
                paths = [frame for node, frame in zip(m["origins"], m["inspection"]["elements"])
                         if node["name"] == "path"]
                self.assertEqual(len(set(paths)), 12)

    def test_matching_first_step_is_only_a_hint(self):
        # The first half of the animation is identical across all meshes.
        # A later divergence must still prevent sharing the entire rotation.
        source = rotor("rotateZ(${t<.5 ? 0 : (t-.5)*(90+i)})")
        self.assertFalse(groups(compile_svg(source, optimization=2)))
        held = rotor("rotateZ(${t<.5 ? 0 : (t-.5)*90})")
        group, = groups(compile_svg(held, optimization=2))
        self.assertEqual(len(group.findall("{*}path")), 10)

    def test_distinct_angular_velocities_do_not_merge_after_a_hold(self):
        source = satellites(False, "60*t + (t<.5 ? 0 : j*(t-.5))")
        runs = groups(compile_svg(source, optimization=2, projection_digits=3))
        self.assertEqual(len(runs), 3)
        self.assertTrue(all(g[0].get("type") == "translate" for g in runs))
