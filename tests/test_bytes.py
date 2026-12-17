"""Exercise opaque binary values in each VM, without requiring Node or image files."""

import json
import unittest
from importlib.util import find_spec

from vela import Compiler, Limits, VelaError
from vela.vm.binary import Bytes
from vela.vm.runtime import Cell

BACKENDS = ("python", "cpp") if find_spec("_vela_nativevm") else ("python",)
PAYLOAD = b"private-data\x00\xff"


def compiler(body, backend, **options):
    vm = Compiler("!vela 0.5;\n" + body, backend=backend, **options)
    vm.globals.update(
        data=Cell(PAYLOAD), other=Cell(Bytes(memoryview(PAYLOAD))), empty=Cell(Bytes())
    )
    return vm


class BytesTests(unittest.TestCase):
    def check_output(self, body, expected):
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                vm = compiler(body, backend)
                self.assertIn(b'out="' + expected + b'"', vm.compile())

    def test_object_semantics_and_parameter_passing(self):
        self.check_output(
            """
            function collect({source}, ...args) { return [source,...args]; }
            const items=collect({source:data}, empty);
            const {byteLength}=items[0];
            const sizes=items.map(x=>x.byteLength);
            svg out=$([typeof data, !!empty, (empty||data)===empty, Array.isArray(data),
                       byteLength, sizes.join("-"), Object.keys(data).length].join(","));
            """,
            b"object,true,true,false,14,14-0,0",
        )

    def test_identity_for_equal_contents(self):
        self.check_output(
            """
            let match=0;
            switch(data) {case other: break; case data: match=1;}
            const map=new Map([[data,1]]);
            const set=new Set([other,data,data]);
            svg out=$([data===other, data===map.keys().next().value, map.has(other),
                       set.size, [data].includes(other), match].join(","));
            """,
            b"false,true,false,2,false,1",
        )

    def test_large_payload_does_not_expand_when_passed_to_a_warm_closure(self):
        body = """
            function identity(x) { return x; }
            for(let i=0;i<20;i++){ identity(i); }
            svg out=$(identity(data).byteLength);
        """
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                vm = compiler(body, backend, limits=Limits(array=2, string=16, allocation=16384))
                vm.globals["data"] = Cell(Bytes(1_000_000))
                self.assertIn(b'out="1000000"', vm.compile())

    def test_explicit_json_replacement(self):
        self.check_output(
            "svg out=$(JSON.stringify([data],(k,v)=>v===data?v.byteLength:v));", b"[14]"
        )

    def test_rejected_operations_do_not_expose_payloads(self):
        for body in (
            "data[0]=1;", "data.byteLength++;", "data.extra=true;", "data.push(1);",
            "const x=data[0];", "const x=data.length;", "const [x]=data;",
            "const x=[...data];", "const x={...data};", "for(const x of data){}",
            "Array.from(data);", "String(data);", "Number(data);", "Math.abs(data);",
            "const x=data+1;", "const x=data<'a';", "const x=''+data;",
            "const x=`${data}`;", "const x={[data]:1};", "[data].join();",
            "JSON.parse(data);", "JSON.stringify(data);", "JSON.stringify({x:[data]});",
        ):
            for backend in BACKENDS:
                with self.subTest(backend=backend, body=body):
                    vm = compiler(body + "svg;", backend)
                    with self.assertRaises(VelaError) as error:
                        vm.compile()
                    self.assertEqual(error.exception.code, "E_TYPE")
                    report = json.dumps(error.exception.diagnostic(vm.source))
                    self.assertNotIn("private-data", report)
                    self.assertEqual(vm.stack, [])
