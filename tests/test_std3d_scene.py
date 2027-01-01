"""Cross-feature scenes, mesh instance isolation and replay of projection inputs."""

import unittest
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, VelaError
from vela.incremental import IncrementalCompiler
from .spatial import LIB, render_source


SCENE = """vela! 0.5;
import {box, catmullRom} from "std:3d";""" + LIB + """
const path=catmullRom([[-1,0,0],[0,1,0],[1,0,0]]);
const cart={...box(.5,1,.5),groups:[0,1,0,1,0,1]};
const lamps=[{type:"ambient",intensity:.4},{type:"directional",direction:[1,2,3]}];
svg! "0 0 240 180" {
  stage! eye="3 4 9" lights=$lamps  {
    rect3! -3 -3 -1 6 6 receiveShadow=true fill=#cccccc;
    mesh3! ...$cart materials=$(["#2493bc",{fill:"#ec592f",specular:.3}])
      transform=$(path.getFrameAt(.5)) castShadow=true
      contours="crease material" hiddenStyle=$({stroke:"#ad99cb","stroke-dasharray":[2,3]});
    point3! 0 .05 2 fill=#ffcc00;
  }
}"""


class FeatureBackendTests(unittest.TestCase):
    def test_renderer_options_cannot_silently_disappear(self):
        for header, item in [
            ("lights=$([])", ""),
            ("", "rect3! 0 0 0 1 1 castShadow=true;"),
            ("", 'circle3! 0 0 0 1 material=$({emissive:"#fff"});'),
            ("", "mesh3! $([[0,0,0],[0,1,0],[1,0,0]]) $([[0,1,2]]) contours=border;"),
        ]:
            source = render_source(item, header)
            with self.subTest(header=header, item=item):
                vm = Compiler(source)
                svg = vm.compile()
                self.assertEqual(vm.manifest(svg)["backend3d"]["used"], "rust")


class SceneTests(unittest.TestCase):
    def test_instance_reuse_checks_mutable_nested_arrays(self):
        source = """vela! 0.5;""" + LIB + """
        const v=[[0,0,0],[1,0,0],[1,1,0],[0,1,0]], f=[[0,1,2]], e=[[0,1]];
        svg! "0 0 200 100" {
          stage! mode=ortho fx=10 fy=10 {
            mesh3! $(v.map(p=>p.slice())) $(f.map(p=>p.slice())) edges=$(e.map(p=>p.slice())) mode=wireframe;
            mesh3! $(v.map(p=>p.slice())) $(f.map(p=>p.slice())) edges=$(e.map(p=>p.slice())) mode=wireframe stroke=red;
            mesh3! $(v.map(p=>p.slice())) $(f.map(p=>p.slice())) edges=$(e.map(p=>p.slice())) mode=wireframe transform="translate(0 1 0)";
            v[1][0]=2;
            mesh3! $(v.map(p=>p.slice())) $(f.map(p=>p.slice())) edges=$(e.map(p=>p.slice())) mode=wireframe;
            e[0]=[1,2];
            mesh3! $(v.map(p=>p.slice())) $(f.map(p=>p.slice())) edges=$(e.map(p=>p.slice())) mode=wireframe;
            f[0]=[1,3,2];
            mesh3! $(v.map(p=>p.slice())) $(f.map(p=>p.slice())) edges=$(e.map(p=>p.slice())) mode=wireframe;
          }
        }"""
        cached = Compiler(source)
        result = cached.compile()
        counters = cached.manifest(result)["backend3d"]["counters"]
        # Recoloring reuses both. Moving and editing coordinates keep topology.
        # Editing only edges or faces still reuses the same world vertices.
        self.assertEqual((counters["topology_hits"], counters["vertex_hits"]), (3, 3))
        for callback in (None, lambda: False):
            reference = Compiler(source, cancel=callback)
            self.assertEqual(result, reference.compile())
            self.assertEqual(
                (cached.steps, cached.allocated), (reference.steps, reference.allocated)
            )
        for edit in ("e[0]=[0,3];", "f[0][0]=false;", "v[1][0]=Infinity;"):
            with self.subTest(edit=edit), self.assertRaises(VelaError) as caught:
                Compiler(source.replace("v[1][0]=2;", edit)).compile()
            self.assertEqual(caught.exception.code, "E_3D")

    def test_scene_projection_reuse_and_invalidation(self):
        options = {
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
            self.assertEqual(compile_scene(SCENE, replay=True), first)
            self.assertIn(b"clip-path=", first)
            self.assertIn(b"stroke-dasharray=", first)
            self.assertNotIn(b"<image", first)
            for old, new in [
                ("[1,2,3]", "[-1,2,3]"),
                ("true fill", "false fill"),
                ("#ad99cb", "#020509"),
                ("#ec592f", "#00ff33"),
                ("[0,1,0,1,0,1]", "[1,0,1,0,1,0]"),
                ("[0,1,0]", "[0,1.1,0]"),
                ("crease material", "silhouette"),
            ]:
                with self.subTest(old=old):
                    self.assertNotEqual(
                        first, compile_scene(SCENE.replace(old, new))
                    )

    def test_two_identical_receivers_have_distinct_clips_after_replay(self):
        svg = """vela! 0.5;""" + LIB + """svg! "0 0 200 100" {
          for(let i=0;i<2;i++) {
            stage! light="2 1 4" {
              rect3! -3 -2 0 6 4 fill=#ddd receiveShadow=true;
              rect3! -1 -1 1 2 2 fill=#036 castShadow=true;
            }
          }
        }"""
        with TemporaryDirectory() as cache:
            for _ in range(2):
                vm = IncrementalCompiler(svg, cache, strict_refs=True)
                root = ET.fromstring(vm.compile())
                vm.store.commit()
                ids = [c.get("id") for c in root.findall(".//{*}clipPath")]
                self.assertEqual(len(set(ids)), 2)
