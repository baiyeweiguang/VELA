"""Compile-time JS features, independently checked against Node.js when available."""

import json
import shutil
import subprocess
import unittest
from contextlib import redirect_stderr, redirect_stdout
from hashlib import sha256
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from vela import (
    Compiler,
    Limits,
    VelaError,
    compile_svg,
    format_source,
    optimize,
    parse,
    serialize,
)
from vela.__main__ import main
from vela.tools.bench import BENCH_SEED, verify
from vela.tools.importer import read_xml

from .test_compiler import EXAMPLES, HEADER
from .test_execution import calculate
from .test_workflow import READY

# Each snippet must also work without Node installed.
CASES = [
    (
        "const x=3,y=x*4,[a,b]=[x,y],{c=b}={};let i,j=4;",
        "[x,y,a,b,c,typeof i,j]",
        "3,12,3,12,12,undefined,4",
    ),
    (
        "const xs=[];for(let i=0,j=4,get=()=>i;i<3;i++,j--){xs.push(()=>[i,j,get()]);}",
        "xs.map(f=>f())",
        "0,4,0,1,3,0,2,2,0",
    ),
    (
        "const x=2;function f(){let x=8,y=x**2;return y;}",
        "[typeof missing,typeof (missing),typeof null,typeof (1+2),typeof false,typeof f,typeof x,f()]",
        "undefined,undefined,object,number,boolean,function,number,64",
    ),
    (
        "",
        "[typeof JSON,typeof Math,typeof Array,typeof Map,typeof Math.random,typeof {},"
        "typeof [],typeof new Set(),typeof 'x',typeof undefined,typeof NaN,typeof ({}).x]",
        "object,object,function,function,function,object,object,object,string,undefined,number,undefined",
    ),
    (
        "const mul=Math.imul;",
        "[mul(0xffffffff,0xffffffff),mul(0x80000001,3),mul(3.9,'4'),"
        "mul(1,Infinity),mul(5),mul(-3,4)]",
        "1,-2147483645,12,0,0,-12",
    ),
    (
        "",
        "[Math.sign(-9),Math.sign(NaN),1/Math.sign(-0),Math.cbrt(-27),Math.cbrt(8),"
        "1/Math.cbrt(-0),Math.cbrt(Infinity),Math.log2(8),Math.log10(1000),Math.log2(0),Math.log10(-1)]",
        "-1,NaN,-Infinity,-3,2,-Infinity,Infinity,3,3,-Infinity,NaN",
    ),
    (
        "",
        "[Math.sinh(0),Math.cosh(0),Math.tanh(Infinity),Math.sinh(-999),Math.cosh(-999),"
        "Math.tanh(-Infinity),Math.SQRT2,Math.SQRT1_2]",
        "0,1,1,-Infinity,Infinity,-1,1.4142135623730951,0.7071067811865476",
    ),
    (
        "",
        "[1,1.2,-0,Infinity,NaN,'3',true].map(Number.isInteger)",
        "true,false,true,false,false,false,false",
    ),
    (
        "const xs=[3,11,1,undefined],a=xs.toSorted(),b=xs.toSorted((a,b)=>a-b),c=xs.toReversed();",
        "JSON.stringify([xs,a,b,c])",
        "[[3,11,1,null],[1,11,3,null],[1,3,11,null],[null,1,11,3]]",
    ),
    (
        "const a=[0,1,2,3],b=a.splice(-3,2,8,9,10),c=a.splice(),d=a.splice(3,undefined,6);",
        "JSON.stringify([a,b,c,d,a.splice(2),a])",
        "[[0,8],[1,2],[],[],[9,6,10,3],[0,8]]",
    ),
    (
        "const xs=[0,1,2,3],s=xs.splice(-Infinity,1.75),same=xs.fill(8,-2,Infinity)===xs;",
        "[s,xs.shift(),xs.unshift(2,3),xs,same,[].shift()===undefined]",
        "0,1,4,2,3,8,8,true,true",
    ),
    (
        "const a=[0,1,2],p={x:3};a.fill(p,1);p.x++;",
        "[a[1]===a[2],a[2].x,a.toReversed()[0]===p]",
        "true,4,true",
    ),
    (
        "const o=Object.groupBy('a😀bc',(x,i)=>i%2);",
        "JSON.stringify(o)",
        '{"0":["a","b"],"1":["😀","c"]}',
    ),
    (
        "const k={},a=[k,k,NaN,NaN,1,'1',-0,0],m=Map.groupBy(a.values(),x=>x);",
        "[m.size,m.get(k).length,m.get(NaN).length,m.get(0).length,m.has(1),m.has('1')]",
        "5,2,2,2,true,true",
    ),
    (
        "const xs=[1,2];const m=Object.groupBy(xs,(x,i)=>{if(!i){xs.push(3);}return i%2;});",
        "JSON.stringify(m)",
        '{"0":[1,3],"1":[2]}',
    ),
    (
        "const x='\\uFEFF  path  \\n'.trim();",
        "[x,x.padEnd(9,'.-'),x.repeat(2.9),x.repeat(-.1),x.repeat(NaN),'😀'.padEnd(4,'ab')]",
        "path,path.-.-.,pathpath,,,😀ab",
    ),
    (
        "const s='a😀b';",
        "[s.startsWith('😀',1),s.endsWith('😀',3),s.includes('b',-1),"
        "s.startsWith('',Infinity),s.includes('a',2),s.endsWith('',-10)]",
        "true,true,true,true,false,true",
    ),
    (
        "",
        "['aaa'.replaceAll('aa','X'),'ab'.replaceAll('','-'),'aba'.replaceAll('a',\"[$$][$&][$`][$']\")]",
        "Xa,-a-b-,[$][a][][ba]b[$][a][ab][]",
    ),
    (
        "let seen=[];const out='😀/a/b'.replaceAll('/',(x,i,s)=>{seen.push([i,s.length]);return i;});",
        "[out,seen,'😀'.replaceAll('','x').length]",
        "😀2a4b,2,6,4,6,5",
    ),
    (
        'const obj=JSON.parse(\'{"b":0,"a":2,"1":1,"b":4,"s":"猫"}\');',
        "JSON.stringify(obj)",
        '{"1":1,"b":4,"a":2,"s":"猫"}',
    ),
    (
        'const read=JSON.parse,write=JSON.stringify;const obj=read(\'{"x":2,"drop":0}\','
        "(k,v)=>k==='drop'?undefined:typeof v==='number'?v*3:v);",
        "write(obj,(k,v)=>k==='x'?v+1:v,2)",
        '{\n  "x": 7\n}',
    ),
    (
        "const a=[NaN,-0,Infinity,undefined,()=>1,1e21,1e-7,1e-6];",
        "JSON.stringify({x:a,y:undefined,z:new Map(),t:new Set()})",
        '{"x":[null,0,null,null,null,1e+21,1e-7,0.000001],"z":{},"t":{}}',
    ),
    (
        "const a={z:4,1:2,a:1},k={toJSON:key=>key};",
        "JSON.stringify([a,a,{k}],['a',1,'z','a','k'])",
        '[{"a":1,"1":2,"z":4},{"a":1,"1":2,"z":4},{"k":"k"}]',
    ),
    (
        "const text=JSON.stringify(['😀'.slice(0,1),'\\n','\\\\','\"']);",
        "[text,JSON.stringify(undefined)===undefined,1/JSON.parse('-0')]",
        r'["\ud83d","\n","\\","\""],true,-Infinity',
    ),
]


class LanguageTests(unittest.TestCase):
    def test_results_and_formatting(self):
        for code, expr, expected in CASES:
            with self.subTest(expr=expr):
                self.assertEqual(calculate(code, expr), expected)
                source = HEADER + code + "svg result=$(String(" + expr + "));"
                for compact in (False, True):
                    self.assertEqual(
                        compile_svg(format_source(source, compact)), compile_svg(source)
                    )

    @unittest.skipUnless(shutil.which("node"), "Node.js not installed")
    def test_node_oracle(self):
        version = int(
            subprocess.check_output(["node", "-p", "process.versions.node.split('.')[0]"])
        )
        if version < 22:
            self.skipTest("Node.js 22+ needed for groupBy")
        items = ["(()=>{" + code + "return String(" + expr + ");})()" for code, expr, _ in CASES]
        output = subprocess.check_output(
            ["node", "-e", "console.log(JSON.stringify([" + ",\n".join(items) + "]))"]
        )
        for (code, expr, _), expected in zip(CASES, json.loads(output), strict=True):
            with self.subTest(expr=expr):
                self.assertEqual(calculate(code, expr), expected)

    def test_errors(self):
        for kind, snippets in {
            "E_NAME": [
                "let x=0,x=1;",
                "let x=1,{a:x}={};",
                "for (let i=0,i=2;;){}",
                "const b=typeof missing.x;",
            ],
            "E_PARSE": [
                "const x=1,y;",
                "let x=2,;",
                "for(let a,b of []){}",
                "for(const i=1,j;;){}",
            ],
            "E_UNINITIALIZED": [
                "let a=typeof b,b=1;",
                "const x=typeof (x);",
                "for(let i=j,j=1;;){}",
            ],
            "E_TYPE": [
                "'ab'.repeat(-1);",
                "'ab'.repeat(Infinity);",
                "[1].toSorted(1);",
                "Object.groupBy([],true);",
                "Map.groupBy({},x=>x);",
                "const x=[];x.push(x);JSON.stringify(x);",
            ],
            "E_UNSUPPORTED": [
                "Object.groupBy([1],x=>'__proto__');",
                "JSON.parse('{\"__proto__\":1}');",
                "JSON.parse('[0]',()=>undefined);",
                "Math.randomInt(1,10);",
                "Math.seed(1);",
            ],
            "E_MACRO_CONTEXT": [
                "macro m(){g;}const x=typeof m;",
                "macro m(){g;}Map.groupBy([1],m);",
            ],
        }.items():
            for stmt in snippets:
                with self.subTest(stmt=stmt), self.assertRaises(VelaError) as err:
                    compile_svg(HEADER + stmt + "svg;")
                self.assertEqual(err.exception.code, kind, stmt)

    def test_strict_json(self):
        for invalid in [
            "",
            "NaN",
            "-Infinity",
            "+2",
            "00",
            "[false,]",
            '{"a":}',
            "[1 2]",
            "null[]",
            "'x'",
            '{"a":1,}',
            "true\u00a0",
        ]:
            with self.subTest(value=invalid), self.assertRaises(VelaError) as err:
                compile_svg(HEADER + f"const d=JSON.parse({json.dumps(invalid)});svg;")
            self.assertEqual(err.exception.code, "E_TYPE")

    def test_limits(self):
        for stmt, limits in [
            ("'abc'.repeat(1e30);", {"string": 10}),
            ("'ab'.padEnd(20);", {"string": 10}),
            ("'abcde'.replaceAll('',\"$'\");", {"string": 10}),
            ("'a'.replaceAll('',x=>'aaaaaa');", {"string": 10}),
            ("[1].unshift(2,3);", {"array": 2}),
            ("[1,2].splice(1,0,3);", {"array": 2}),
            ("Map.groupBy('abcd',x=>x);", {"array": 2}),
            ("Object.groupBy('abc',()=>1);", {"array": 2}),
            ("const a=[1];Map.groupBy(a,x=>a.push(x));", {"steps": 40}),
            ("[2,1].toSorted((a,b)=>{while(true){}return 0;});", {"steps": 40}),
            ("JSON.parse('[1,2,3]');", {"array": 2}),
            ("JSON.parse('[[[]]]');", {"depth": 2}),
            ("JSON.stringify([[[0]]]);", {"depth": 2}),
            ("JSON.stringify(['abcd','abcd']);", {"string": 10}),
            ("while(Math.random()>=0){}", {"steps": 30}),
        ]:
            with self.subTest(stmt=stmt), self.assertRaises(VelaError) as err:
                compile_svg(HEADER + stmt + "svg;", limits=Limits(**limits))
            self.assertEqual(err.exception.code, "E_BUDGET", stmt)


class RandomTests(unittest.TestCase):
    scene = (
        HEADER
        + """
    const r=Math.random;
    macro stars(n) {
        for(let i=0;i<n;i++) {
            const x=r()*100,y=r()*100;
            circle $x $y 1 { animate opacity begin=$(r()+'s') dur=2s values="0;1;0"; }
        }
    }
    svg "0 0 100 100" { stars(6); }
    """
    )

    def test_known_sequence_and_short_circuit(self):
        source = (
            HEADER
            + "true||Math.random(); const xs=Array.from({length:3},Math.random);svg r=$(xs.join());"
        )
        vm = Compiler(source, seed=0)
        self.assertIn(
            b' r="0.8833108082136426,0.43152799704850997,0.026433771592597743"', vm.compile()
        )
        self.assertEqual(vm.random_calls, 3)
        self.assertEqual(
            calculate("const xs=Array.from({length:300},Math.random);", "xs.every(x=>x>=0&&x<1)"),
            "true",
        )

    def test_auto_seed_and_replay(self):
        with patch("vela.vm.runtime.secrets.randbits", side_effect=[42, 7]) as entropy:
            untouched = Compiler(HEADER + "false&&Math.random();svg;")
            self.assertIsNone(untouched.manifest(untouched.compile())["seed"])
            first, second = Compiler(self.scene), Compiler(self.scene)
            a, b = first.compile(), second.compile()
            self.assertNotEqual(a, b)
            for vm, out in ((first, a), (second, b)):
                manifest = vm.manifest(out)
                self.assertEqual(manifest["random_calls"], 18)
                self.assertEqual(manifest["random_algorithm"], "splitmix64-v1")
                seed = manifest["seed"]
                self.assertEqual(serialize(parse(self.scene, seed=seed)), out)
                self.assertEqual(compile_svg(format_source(self.scene, True), seed=seed), out)
                self.assertNotIn(b"script", out)
            self.assertEqual(entropy.call_count, 2)
        for bad in (True, -1, 1.2, 2**53, "7"):
            with self.assertRaises(ValueError):
                compile_svg(self.scene, seed=bad)

    def test_source_seed_and_macro_replay(self):
        src = (
            HEADER
            + """
        function series(k) {
            !seed $k;
            return Array.from({length:8},Math.random);
        }
        const a=series(0), b=series(0);
        !seed $(4-4);
        const c=Array.from({length:8},Math.random);
        svg a=$(a.join()) b=$(b.join()) c=$(c.join());
        """
        )
        with patch("vela.vm.runtime.secrets.randbits") as entropy:
            vm = Compiler(src)
            out = vm.compile()
            self.assertEqual(vm.random_calls, 24)
            self.assertEqual(vm.random_position, 8)
            self.assertEqual(vm.seed, 0)
            self.assertEqual(compile_svg(format_source(src, True), seed=91), out)
            self.assertEqual(
                len(
                    {a.value for a in vm.document.nodes[0].attributes if a.name in ("a", "b", "c")}
                ),
                1,
            )
            entropy.assert_not_called()

        example = (EXAMPLES / "reflection.vela").read_text()
        vm = Compiler(example, seed=19, strict_refs=True)
        self.assertEqual(vm.compile(), (EXAMPLES / "reflection.svg").read_bytes())
        polygons = read_xml(serialize(vm.document))
        self.assertEqual(vm.active_seed, 42)
        self.assertEqual(vm.random_calls, 1659)
        # Two passes recompute the points, with different palettes.
        root = polygons.nodes[0]
        ridges = [node for node in root.children if node.name == "polygon"]
        reflected = [
            child
            for g in root.children
            if g.name == "g"
            for child in g.children
            if child.name == "polygon"
        ]
        self.assertEqual(len(ridges), 3)
        for node, mirror in zip(ridges, reflected, strict=True):
            first = {a.name: a.value for a in node.attributes}
            second = {a.name: a.value for a in mirror.attributes}
            self.assertEqual(first["points"], second["points"])
            self.assertNotEqual(first["fill"], second["fill"])

    def test_reset_to_initial_seed(self):
        src = (
            HEADER
            + """
        const a=Math.random();
        !seed 0x2a;
        const b=Math.random();
        !seed;
        svg a=$a b=$b c=$(Math.random());
        """
        )
        events = []
        with patch("vela.vm.runtime.secrets.randbits", return_value=0) as entropy:
            vm = Compiler(src, on_step=lambda e, d: events.append(e))
            out = vm.compile()
            entropy.assert_called_once()
        self.assertEqual(out, compile_svg(format_source(src, True), seed=0))
        self.assertIn(b'a="0.8833108082136426" b="0.7415648787718233" c="0.8833108082136426"', out)
        self.assertEqual(vm.manifest(out)["random_calls"], 3)
        self.assertEqual(
            [(e["active_seed"], e["random_position"]) for e in events if e["name"] == "seed"],
            [(42, 0), (0, 0)],
        )
        self.assertEqual(compile_svg(HEADER + "!seed 23;svg;"), compile_svg(HEADER + "svg;"))
        self.assertEqual(calculate("const seed=0;", "!seed"), "true")

    def test_bad_seed_and_reset_budget(self):
        for argument in (
            "1.5",
            "9007199254740992",
            "$(-1)",
            "$(NaN)",
            "$(Infinity)",
            "$(true)",
            "$('7')",
            "$(null)",
        ):
            with self.subTest(argument=argument), self.assertRaises(VelaError) as err:
                compile_svg(HEADER + "!seed " + argument + ";svg;")
            self.assertEqual(err.exception.code, "E_TYPE")
        for bad in ("!seed 1 2;", "!seed 1", "!seed -1;", "!seed foo;"):
            with self.subTest(bad=bad), self.assertRaises(VelaError) as err:
                compile_svg(HEADER + bad + "svg;")
            self.assertEqual(err.exception.code, "E_PARSE")
        with self.assertRaises(VelaError) as err:
            compile_svg(HEADER + "while(true){!seed 7;Math.random();}svg;", limits=Limits(steps=40))
        self.assertEqual(err.exception.code, "E_BUDGET")

    def test_failed_compile_seed(self):
        source = HEADER + "const r=Math.random();svg x=$(r<.5?null:1);"
        with patch("vela.vm.runtime.secrets.randbits", return_value=3):
            with self.assertRaises(VelaError) as error:
                compile_svg(source)
        info = error.exception.diagnostic(source)
        self.assertEqual(info["seed"], 3)
        with self.assertRaises(VelaError) as replay:
            compile_svg(source, seed=info["seed"])
        self.assertEqual(replay.exception.diagnostic(source), info)
        self.assertIn(b'x="1"', compile_svg(source, seed=42))

    def test_cli(self):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            src = folder / "stars.vela"
            src.write_text(self.scene)
            svg, manifest = folder / "out.svg", folder / "build.json"
            for cmd in ("compile", "check", "steps"):
                args = [cmd, str(src), "--manifest", str(manifest), "--seed", "42"]
                if cmd == "compile":
                    args.extend(["-o", str(svg)])
                with redirect_stdout(StringIO()):
                    self.assertEqual(main(args), 0)
                data = json.loads(manifest.read_text())
                self.assertEqual(data["seed"], 42)
                self.assertEqual(data["output_bytes"], len(svg.read_bytes()))
                self.assertEqual(data["output_sha256"], sha256(svg.read_bytes()).hexdigest())
            self.assertEqual(svg.read_bytes(), compile_svg(self.scene, seed=42))
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                main(["check", str(src), "--seed", "-1"])

    @unittest.skipUnless(READY, "requires the optional tokenizer")
    def test_optimizer_and_benchmark(self):
        with patch("vela.vm.runtime.secrets.randbits", return_value=13) as entropy:
            compact = optimize(self.scene)
            entropy.assert_called_once()
        self.assertEqual(compile_svg(self.scene, seed=13), compile_svg(compact, seed=13))
        svg = compile_svg(self.scene, seed=BENCH_SEED)
        report = verify(
            {"pretty": self.scene, "optimized": optimize(self.scene, seed=BENCH_SEED)},
            read_xml(svg),
            {},
        )
        self.assertTrue(all(row["structure_equal"] for row in report.values()))
