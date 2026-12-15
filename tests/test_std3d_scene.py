"""Cross-feature scenes, mesh instance isolation and replay of projection inputs."""

import unittest
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, VelaError
from vela.incremental import IncrementalCompiler

from .test_motion import BACKENDS
from .test_native3d import NATIVE

SCENE = """!vela 0.5;
import {box, catmullRom, join, transform, raycast} from "std:3d";
const path=catmullRom([[-1,0,0],[0,1,0],[1,0,0]]);
const block=box(.5);
const cart=join([block,transform(block,[1,0,0,0,0,1,0,0,0,0,1,0,0,.5,0,1])]);
const ground=box(6,.1,6);
const hit=raycast(ground,[0,5,0],[0,-1,0]);
const lamps=[{type:"ambient",intensity:.4},{type:"directional",direction:[1,2,3]}];
svg "0 0 240 180" {
  !space3d eye="3 4 9" lights=$lamps dur=2s samples=4 {
    rect -3 -3 -1 6 6 receiveShadow=true fill=#cccccc;
    mesh ...cart materials=$(["#2493bc",{fill:"#ec592f",specular:.3}])
      transform=$(t=>path.getFrameAt(t)) castShadow=true
      contours="crease material" hiddenStyle=$({stroke:"#ad99cb","stroke-dasharray":[2,3]});
    point 0 $(hit.point[1]) 2 fill=#ffcc00;
  }
}"""


class FeatureBackendTests(unittest.TestCase):
    def test_renderer_options_cannot_silently_disappear(self):
        for header, item in [
            ("lights=$([])", ""),
            ("", "rect 0 0 0 1 1 castShadow=true;"),
            ("", 'circle 0 0 0 1 material=$({emissive:"#fff"});'),
            ("", "mesh $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,1,2]]) contours=border;"),
        ]:
            source = f"!vela 0.5; svg {{ !space3d {header} {{ {item} }} }}"
            with (
                self.subTest(header=header, item=item),
                self.assertRaises(VelaError) as caught,
            ):
                Compiler(source, backend3d="python").compile()
            self.assertEqual(caught.exception.code, "E_BACKEND")


@unittest.skipUnless(NATIVE, "requires native 3D")
class SceneTests(unittest.TestCase):
    def test_instance_reuse_checks_mutable_nested_arrays(self):
        source = """!vela 0.5;
        const v=[[0,0,0],[1,0,0],[1,1,0],[0,1,0]], f=[[0,1,2]], e=[[0,1]];
        svg "0 0 200 100" {
          !space3d mode=ortho fx=10 fy=10 {
            mesh $v $f edges=$e mode=wireframe;
            mesh $v $f edges=$e mode=wireframe stroke=red;
            mesh $v $f edges=$e mode=wireframe transform="translate(0 1 0)";
            v[1][0]=2;
            mesh $v $f edges=$e mode=wireframe;
            e[0]=[1,2];
            mesh $v $f edges=$e mode=wireframe;
            f[0]=[1,3,2];
            mesh $v $f edges=$e mode=wireframe;
          }
        }"""
        cached = Compiler(source, backend3d="cpp")
        result = cached.compile()
        counters = cached.manifest(result)["backend3d"]["counters"]
        self.assertEqual((counters["topology_hits"], counters["vertex_hits"]), (3, 1))
        for renderer, callback in (("python", None), ("cpp", lambda: False)):
            reference = Compiler(source, backend3d=renderer, cancel=callback)
            self.assertEqual(result, reference.compile())
            self.assertEqual(
                (cached.steps, cached.allocated), (reference.steps, reference.allocated)
            )
        for edit in ("e[0]=[0,3];", "f[0][0]=false;", "v[1][0]=Infinity;"):
            with self.subTest(edit=edit), self.assertRaises(VelaError) as caught:
                Compiler(source.replace("v[1][0]=2;", edit), backend3d="cpp").compile()
            self.assertEqual(caught.exception.code, "E_3D")

    def test_animated_scene_projection_reuse_and_invalidation(self):
        results = []
        for backend in BACKENDS:
            options = {
                "backend3d": "cpp",
                "backend": backend,
                "strict_refs": True,
                "strict_svg": True,
            }
            with TemporaryDirectory() as cache:

                def compile_scene(src, *, replay=False, cache=cache, options=options):
                    vm = IncrementalCompiler(src, cache, **options)
                    output = vm.compile()
                    vm.store.commit()
                    if replay:
                        self.assertEqual(vm.store.stats.get("projection_hits"), 1)
                    full = Compiler(src, **options)
                    self.assertEqual(full.compile(), output)
                    self.assertEqual(
                        full.manifest(output)["budget_used"],
                        vm.manifest(output)["budget_used"],
                    )
                    return output

                first = compile_scene(SCENE)
                results.append(first)
                self.assertEqual(compile_scene(SCENE, replay=True), first)
                self.assertIn(b"clip-path=", first)
                self.assertIn(b"stroke-dasharray=", first)
                self.assertIn(b"animate", first)
                self.assertNotIn(b"<image", first)
                # Numerical seams in the shadow receiver and hidden edges must
                # not produce hundreds of redundant cuts for a four-step move.
                self.assertLess(len(first), 220_000)
                for old, new in [
                    ("[1,2,3]", "[-1,2,3]"),
                    ("true fill", "false fill"),
                    ("#ad99cb", "#020509"),
                    ("#ec592f", "#00ff33"),
                    ("[0,1,0]", "[0,1.1,0]"),
                    ("crease material", "silhouette"),
                ]:
                    with self.subTest(old=old):
                        self.assertNotEqual(
                            first, compile_scene(SCENE.replace(old, new))
                        )
        self.assertEqual(results[0], results[-1])

    def test_two_identical_receivers_have_distinct_clips_after_replay(self):
        svg = """!vela 0.5;svg "0 0 200 100" {
          for(let i=0;i<2;i++) {
            !space3d light="2 1 4" {
              rect -3 -2 0 6 4 fill=#ddd receiveShadow=true;
              rect -1 -1 1 2 2 fill=#036 castShadow=true;
            }
          }
        }"""
        with TemporaryDirectory() as cache:
            for _ in range(2):
                vm = IncrementalCompiler(svg, cache, backend3d="cpp", strict_refs=True)
                root = ET.fromstring(vm.compile())
                vm.store.commit()
                ids = [c.get("id") for c in root.findall(".//{*}clipPath")]
                self.assertEqual(len(set(ids)), 2)
