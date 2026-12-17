"""Read-only numeric views and snapshot keys, including builds without Node."""

import json
import unittest
from array import array
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import Compiler, VelaError
from vela.incremental import IncrementalCompiler
from vela.incremental.store import digest
from vela.vm.binary import TypedArray
from vela.vm.runtime import Cell

from .test_modules import BACKENDS, HEADER


def typed(kind, values):
    return TypedArray(kind, array(kind, values).tobytes())


class TypedArrayTests(unittest.TestCase):
    def test_numeric_views_follow_vm_number_and_reference_rules(self):
        source = HEADER + """
            const [a,...tail]=v;
            const {length,byteLength}=v;
            let total=0;
            for(const x of v){total+=x;}
            const data=Array.from(v,(n,i)=>n+i);
            svg values=$([a,tail.join("-"),length,byteLength,v[2],v[3]===undefined,
                          total,data.join("-"),Object.keys(v).join("-"),[...v].length,
                          v===v,v===copy,new Set([v,copy]).size,typeof v,
                          Array.isArray(v),!!empty,empty.length].join(","));
        """
        for backend in BACKENDS:
            for kind in "fdHI":
                with self.subTest(backend=backend, kind=kind):
                    data = typed(kind, [1, 2, 3])
                    vm = Compiler(source, backend=backend)
                    vm.globals.update(v=Cell(data), copy=Cell(TypedArray(kind, data.data)),
                                      empty=Cell(typed(kind, [])))
                    expected = (f'values="1,2-3,3,{len(data.data)},3,true,6,1-3-5,0-1-2,'
                                '3,true,false,2,object,false,true,0"')
                    self.assertIn(expected.encode(), vm.compile())

    def test_buffers_are_immutable_and_do_not_leak_into_text(self):
        for backend in BACKENDS:
            for stmt in ("v[0]=1;", "v.length=2;", "v.byteLength++;", "String(v);",
                         "JSON.stringify({data:v});", "Number(v);"):
                with self.subTest(backend=backend, stmt=stmt):
                    vm = Compiler(HEADER + stmt + "svg;", backend=backend)
                    data = typed("I", [8654321])
                    vm.globals["v"] = Cell(data)
                    with self.assertRaises(VelaError) as exc:
                        vm.compile()
                    self.assertEqual(exc.exception.code, "E_TYPE")
                    self.assertNotIn("8654321", json.dumps(exc.exception.diagnostic(vm.source)))
                    self.assertEqual(data[0], 8654321)

    def test_visual_reuse_is_sensitive_to_element_type_and_aliases(self):
        source = HEADER + """
            macro draw(x,y){g data-item=$(x[0]) data-eq=$(String(x===y));}
            svg {draw(v,w);}
        """
        payload = typed("I", [1065353216]).data
        for backend in BACKENDS:
            with TemporaryDirectory() as root:
                for kind, alias, expected in (("I", True, 1065353216), ("f", True, 1), ("f", False, 1)):
                    v = TypedArray(kind, payload)
                    w = v if alias else TypedArray(kind, payload)
                    for _ in range(2):
                        vm = IncrementalCompiler(source, root, backend=backend)
                        vm.globals.update(v=Cell(v), w=Cell(w))
                        result = vm.compile()
                        self.assertIn(f'data-item="{expected}"'.encode(), result)
                        self.assertIn(f'data-eq="{str(alias).lower()}"'.encode(), result)
                        vm.store.commit()
                    self.assertGreater(vm.store.stats["macro_hits"], 0)

    def test_repeated_reads_do_not_rehash_whole_buffers(self):
        source = HEADER + """
            import {sample} from "std:audio";
            macro draw(x){circle $(x[0]) 1 1;}
            const w=sample(pcm);
            svg {
                for(let i=0;i<10;i++){draw(pcm);}
                for(let i=0;i<10;i++){!sound $(1/sampleRate) $w begin=$(i/sampleRate);}
            }
        """
        with TemporaryDirectory() as root, patch("vela.incremental.digest", wraps=digest) as hash_data:
            vm = IncrementalCompiler(source, root)
            vm.globals["pcm"] = Cell(TypedArray("f", bytes(400_000)))
            vm.compile()
            # One snapshot for the typed value, one for the waveform that borrows it.
            self.assertEqual(hash_data.call_count, 2)

    def test_pcm_key_includes_shape_format_and_bytes(self):
        source = HEADER + """
            import {sample} from "std:audio";
            const w=sample(pcm,sampleRate,n);
            svg { !sound $(2/sampleRate) $w; }
        """
        for backend in BACKENDS:
            with TemporaryDirectory() as root:
                data = typed("f", [.25, .5, -.25, .125])
                for samples, channels, hits in (
                    (data, 1, 0), (data, 1, 1), (data, 2, 0), (data, 2, 1),
                    (TypedArray("d", data.data), 1, 0), (typed("f", [0, .5, -.25, .125]), 1, 0),
                ):
                    full = Compiler(source, backend=backend)
                    inc = IncrementalCompiler(source, root, backend=backend)
                    for vm in (full, inc):
                        vm.globals.update(pcm=Cell(samples), n=Cell(float(channels)))
                        vm.compile()
                    self.assertEqual(full.audio, inc.audio)
                    self.assertEqual((full.steps, full.allocated), (inc.steps, inc.allocated))
                    self.assertEqual(inc.store.stats["pcm_hits"], hits)
                    inc.store.commit()
