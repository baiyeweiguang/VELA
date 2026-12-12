"""Shared JS snippets are evaluated independently by VELA and by Node.js."""

import json
import random
import shutil
import subprocess
import unittest

from vela import Compiler, Limits, VelaError, compile_svg, format_source, serialize

from .test_compiler import HEADER
from .test_execution import calculate

CASES = [
    (
        "rgb",
        "const n=0x04_79_ff;const hex=x=>x.toString(16).padStart(2,'0');",
        "'#'+[n>>>16,n>>8&255,n&255].map(hex).join('')",
        "#0479ff",
    ),
    (
        "literals",
        "const mask=0b1000_0011;",
        "[mask,0o12,0XFf,1_000,2.0_1e+0_2,0xFF.toString(16)]",
        "131,10,255,1000,201,ff",
    ),
    (
        "bits",
        "let a=1;a<<=31;let b=a;b>>>=31;let c=63;c&=15;c^=3;c|=32;c>>=1;",
        "[a,b,c,~0,1<<33,(-1>>>0),0xffffffff>>1,(1|2^3&4),2+3<<1,NaN|Infinity]",
        "-2147483648,1,22,-1,2,4294967295,-1,3,10,0",
    ),
    (
        "compound",
        "let x=5;x%=3;x**=3;let y=0;y??=7;y||=12;y&&=8;const a=[];a[0]??=0;",
        "[x,y,a[0]]",
        "8,8,0",
    ),
    (
        "prefix",
        "",
        "[parseInt(' -0xFFpx'),parseInt('10.9',2),parseInt('0x',16),parseInt('z',36),"
        "parseInt('123',1),Number.parseInt('0b11'),1/parseInt('-0'),parseFloat('3.5e+2ms'),"
        "Number.parseFloat(' -1e'),parseFloat('Infinity!'),parseFloat('px'),parseFloat('0x1')]",
        "-255,2,NaN,35,NaN,0,-Infinity,350,-1,Infinity,NaN,0",
    ),
    (
        "math",
        "",
        "[Math.hypot(3,4),Math.hypot(),Math.hypot(NaN,Infinity),"
        "Math.log(Math.E),Math.log(0),Math.log(-1),Math.exp(0),Math.exp(900),Math.exp(-Infinity)]",
        "5,0,Infinity,1,-Infinity,NaN,1,Infinity,0",
    ),
    (
        "units",
        "const s='a🐦b';",
        "[s.length,s.slice(1,-1),s.slice(-3,3),s.split('').length,s.split('').join(''),"
        "Array.from(s).length,s.replace('b',(v,i,t)=>i+t.length),''.padStart(5,'ab'),'a'.padStart(2,'')]",
        "4,🐦,🐦,4,a🐦b,3,a🐦7,ababa,a",
    ),
    (
        "replace",
        "",
        """['aba'.replace('a','x'),'ab'.replace('b',"$$$&$`$'"),'ab'.replace('','!'),
      'abc'.replace('x',()=>missing()),'abc'.replace('b',(m,i,s)=>s[i]+i)]""",
        "xba,a$ba,!ab,abc,ab1c",
    ),
    (
        "split",
        "",
        """['x:y::'.split(':').join('|'),'a--b--c'.split('--',2).join('|'),
      'ab'.split(undefined,0).length,'ab'.split('').join('/'),'a'.split().length,
      ''.split('').length,'a'.padStart(3)]""",
        "x|y||,a|b,0,a/b,1,0,  a",
    ),
    (
        "from",
        "const a=Array.from({length:3,1:4},(x,i)=>(x??3)*i);",
        "[a,Array.from('xy',(x,i)=>x+i),Array.from({length:-3}).length]",
        "0,4,6,x0,y1,0",
    ),
    (
        "reduce",
        "const a=[2,4,6];const b=a.filter((x,i,t)=>i!==1&&t===a);",
        "[b,b.reduce((s,x,i,t)=>s+x+i+t.length,0),a.reduce((s,x)=>s+x),[].reduce((a,b)=>a+b,7)]",
        "2,6,13,12,7",
    ),
    (
        "forEach",
        "const a=[1,2,3];let s='';const r=a.forEach((x,i,t)=>{s+=x+i;t.push(4);});",
        "[s,r===undefined,a]",
        "135,true,1,2,3,4,4,4",
    ),
    (
        "sort",
        "const a=[4,10,2,undefined];const same=a.sort()===a;const order=a.join('/');"
        "const b=[[3,'a'],[1,'b'],[3,'c']].sort(([x],[y])=>x-y);",
        "[same,order,a.sort((a,b)=>b-a).join('/'),b.map(([,v])=>v).join('')]",
        "true,10/2/4/,10/4/2/,bac",
    ),
    (
        "object",
        "const o={z:4,42:'a',2:'b','01':3,4294967295:1,x:2};",
        "[Object.keys(o).join('/'),Object.entries(o).map(([k,v])=>k+v).join('/'),"
        "Object.values([3,4]),Object.keys('😀')]",
        "2/42/z/01/4294967295/x,2b/42a/z4/013/42949672951/x2,3,4,0,1",
    ),
    (
        "parameters",
        "const f=([x,y=x+1]=[3],{r=2,...style}={},...rest)=>[x,y,r,style.fill??'none',...rest];",
        "[f(),f([1,2],{r:0,fill:'cyan'},8,9)]",
        "3,4,2,none,1,2,0,cyan,8,9",
    ),
    (
        "defaults",
        "let n=0;function f(x=++n,y=x??7,...args){return [x,y,args.length];}",
        "[f(null),f(undefined,0,2),n]",
        ",7,0,1,0,1,1",
    ),
    (
        "patterns",
        "const {point:[x,,...xs],style:{fill:ink='gold'}={},...rest}={point:[2,5,7,9],r:4};"
        "const [first,...tail]='🐦xy';",
        "[x,xs,ink,rest.r,first,tail]",
        "2,7,9,gold,4,🐦,x,y",
    ),
    (
        "assignment",
        "let x=1;let y=2;[x,y]=[y,x];const a={};let z;({p:a.x,q:z=3}={p:7});"
        "const b=[];[b[0],...b[1]]=[4,5,6];",
        "[x,y,a.x,z,b]",
        "2,1,7,3,4,5,6",
    ),
    (
        "closures",
        "const a=[];for(let [i,j]=[0,4];i<2;i++){a.push(()=>i+j);}"
        "for(const {n} of [{n:1},{n:5}]){a.push(()=>n);}",
        "a.map(f=>f())",
        "4,5,1,5",
    ),
    (
        "optional",
        "let i=0;const o={f:x=>2*x,a:[3]};const p=null;",
        "[o.f?.(4),o?.a?.[0],o.g?.(i++),p?.[i++].a.b(),p?.fn(missing()),i,false??4,0??4,"
        "null??undefined??7, (false||0)??3, true?.5:.4]",
        "8,3,,,,0,false,0,7,0,0.5",
    ),
    (
        "assignment_evaluation_order",
        "const a=[5];let i=0;const o={};[o[a.pop()]]=a;[o[i++]=i]=[];({x:o[i++]=i}={});",
        "[o[5]===undefined,o[0],o[1],i]",
        "true,1,2,2",
    ),
    (
        "optional_receiver",
        "const a=[1,2,3];const o=null;",
        "[(a?.slice)(1),a.slice?.(0,1),o?.fn().x??4,(o?.fn)?.()]",
        "2,3,1,4,",
    ),
    (
        "short_assign",
        "let i=0;const a=[3];a[i++]??=missing();a[0]&&=5;a[0]||=missing();const o={};o.x??=a[0];",
        "[i,o.x]",
        "1,5",
    ),
    (
        "case",
        "let s='';let i=0;do{i++;switch(i){case 1:continue;case 2:s+='a';"
        "case 3:s+='b';break;default:s+='c';}s+=i;}while(i<4);",
        "s",
        "ab2b3c4",
    ),
    (
        "default_case",
        "function f(x){switch(x){case '3':return 0;default:return 1;case 3:return 2;}}"
        "let n=0;do{n++;break;}while(missing());",
        "[f('3'),f(3),f(false),n]",
        "0,2,1,1",
    ),
    (
        "map",
        "const m=new Map([['r',2],['x',3]]);m.set('r',4).set('y',1);"
        "const a=[];for(const [k,v] of m){a.push(k+v);}m.delete('x');m.set('x',5);",
        "[a,m.size,m.get('r'),m.has('y'),...m.keys(),...m.values()]",
        "r4,x3,y1,3,4,true,r,y,x,4,1,5",
    ),
    (
        "set",
        "const a={};const b={};const s=new Set([true,1,'1',a,a,b,NaN,NaN,-0,0]);"
        "const n=s.size;const has=s.has(NaN);s.clear();s.add(3).add(4);",
        "[n,has,s.size,[...s],s.delete(5),Array.from(s.entries())]",
        "7,true,2,3,4,false,3,3,4,4",
    ),
    (
        "identity",
        "const a={};const b={};const m=new Map();"
        "m.set(a,7).set(b,2).set(true,'bool').set(1,'num').set(NaN,9);",
        "[m.size,m.get(a),m.get(b),m.get(true),m.get(1),m.get(0/0)]",
        "5,7,2,bool,num,9",
    ),
    (
        "mutation",
        "const m=new Map([['a',1],['b',2]]);const x=[];"
        "m.forEach((v,k,t)=>{x.push(k+v);if(k==='a'){t.delete('b');t.set('c',3);}});"
        "const s=new Set('abb');s.forEach((v,k)=>x.push(v+k));",
        "[x,Math.max(...m.values()),...s.keys()]",
        "a1,c3,aa,bb,3,a,b",
    ),
    (
        "iterator",
        "const m=new Map([['a',1],['b',2]]);const it=m.entries();"
        "const first=it.next();m.set('d',4);const rest=[...it];",
        "[first.value,first.done,rest,it.next().done]",
        "a,1,false,b,2,d,4,true",
    ),
    ("templates", "const f=({x=`a${`b${1}`}`}={})=>x;", "f()", "ab1"),
]


class DrawingTests(unittest.TestCase):
    def test_examples_and_formatting(self):
        for name, code, expr, expected in CASES:
            with self.subTest(name=name):
                self.assertEqual(calculate(code, expr), expected)
                source = HEADER + code + "svg result=$(String(" + expr + "));"
                reference = compile_svg(source)
                for compact in (True, False):
                    formatted = format_source(source, compact)
                    self.assertEqual(compile_svg(formatted), reference)
                    self.assertEqual(format_source(formatted, compact), formatted)

    @unittest.skipUnless(shutil.which("node"), "Node.js not installed")
    def test_node_oracle(self):
        js = ",\n".join(
            "(()=>{" + code + "return String(" + expr + ");})()" for _, code, expr, _ in CASES
        )
        output = subprocess.check_output(["node", "-e", "console.log(JSON.stringify([" + js + "]))"])
        for (name, code, expr, _), reference in zip(CASES, json.loads(output), strict=True):
            with self.subTest(name=name):
                self.assertEqual(calculate(code, expr), reference)

    @unittest.skipUnless(shutil.which("node"), "Node.js not installed")
    def test_numeric_and_unicode_boundaries(self):
        # Fixed data, independent execution in Node and VELA, no JS randomness.
        rng = random.Random(314)
        nums = [
            "0",
            "-0",
            "NaN",
            "Infinity",
            "-Infinity",
            "2**53",
            "1e20",
            "3.25",
            "0x8000_0000",
            "1e-12",
            "-1e308",
            "4294967299",
        ]
        nums += [str(rng.uniform(-1e12, 1e12)) for _ in range(15)]
        strings = [
            "",
            "3.5e+2",
            " -1.e-3",
            "0xffr",
            "0b101",
            "@",
            "20px",
            "+Infinitya",
            "1e+",
            "\ufeff    +0.5",
            "0X01",
            "z",
            "-0x",
            "-0",
            "00019",
            " ff00c0",
            "-01.7x",
            "1_000",
        ]
        for name, body in [
            (
                "bits",
                "const nums=[" + ",".join(nums) + "];for(const a of nums){for(const b of nums){"
                "out.push(~a,a&b,a|b,a^b,a<<b,a>>b,a>>>b);}}",
            ),
            (
                "prefix",
                "for(const s of " + json.dumps(strings) + "){out.push(parseFloat(s));"
                "for(let r=-1;r<=38;r++){out.push(parseInt(s,r));}}",
            ),
            (
                "unicode",
                """for(const s of ['xy','ababa','a💡b','💡💡','⭐😀','*^*','']){
              for(let i=-7;i<=7;i++){
                for(let j=-7;j<=7;j++){out.push(s.slice(i,j).length);}
                out.push(s.padStart(i,'x😀').length,s.split('a',i).length,s.split('',i).length);
              }
            }""",
            ),
        ]:
            with self.subTest(name=name):
                code = "const out=[];" + body
                expr = "out.join('|')"
                expected = subprocess.check_output(["node", "-p", code + expr], text=True).strip()
                self.assertEqual(calculate(code, expr).split("|"), expected.split("|"))

    def test_visual_macros(self):
        src = (
            HEADER
            + """
            macro dot([x,y], {r=3,...attrs}={},...labels) {
              circle $x $y $r ...attrs;
              if(labels.length){text $x $y { !text $(labels.join(" ")); }}
            }
            const points=new Map([["a",[1,2]],["b",[4,5]]]);
            svg {
              for(const [k,p] of points){
                switch(k){
                  case "a": dot(p,{fill:"red"},"x",k);break;
                  default: dot(p);
                }
              }
              "switch" {g;}
            }
        """
        )
        expected = HEADER + 'svg{circle 1 2 3 fill=red;text 1 2{!text "x a";}circle 4 5 3;"switch"{g;}}'
        self.assertEqual(compile_svg(src), compile_svg(expected))

    def test_errors(self):
        for code, examples in {
            "E_NAME": [
                "const [x,x]=[1,2];",
                "let {a:x}=o;const x=1;",
                "const f=({x},x)=>x;",
                "macro f([x]){let x=2;}",
                "for(const [a,a] of []){}",
                "switch(1){case 1:let a;case 2:let a;}",
            ],
            "E_UNINITIALIZED": [
                "const [a=b,b=1]=[];",
                "function f(a=b,b=1){}f();",
                "for(let [a] of a){}",
                "switch(1){case 1:a();break;default:let a;}",
            ],
            "E_PARSE": [
                "const [...a,b]=[];",
                "const f=(...a,)=>a;",
                "const {a};",
                "const v=1??2||3;",
                "const v=1&&2??3;",
                "switch(1){default:default:}",
            ],
            "E_CONTROL_FLOW": ["switch(1){case 1:continue;}", "switch(0){case 1:function f(){break;}}"],
            "E_UNSUPPORTED": [
                "const a=new Date();",
                "const s=new Array(4);",
                "const f=new Function();",
                "const Map=()=>1;new Map();",
                "let o={};o?.x=3;",
                "const x=0==0;",
                "Date.now();",
                "const a={};const b=a.__proto__;",
                "const a=0;const b=a.constructor;",
            ],
            "E_TYPE": [
                "const [x]=1;",
                "const {}=null;",
                "const x=1;[x]=[2];",
                "const m=new Map([1]);",
                "const s=new Set({});",
                "[].reduce((x,y)=>x+y);",
                "[].sort(2);",
                "[].filter(5);",
                "Array.from(null);",
                "Object.keys(null);",
                "const o=null;const a=(o?.a).b;",
                "const a=({})?.a.b;",
                "const o={f:3};o.f?.();",
            ],
        }.items():
            for snippet in examples:
                with self.subTest(snippet=snippet), self.assertRaises(VelaError) as error:
                    compile_svg(HEADER + snippet + "svg;")
                self.assertEqual(error.exception.code, code, snippet)

    def test_reject_svg_objects(self):
        for expr in ["[1].sort()", "new Map()", "new Set()", "new Set().keys()"]:
            with self.subTest(expr=expr), self.assertRaises(VelaError) as error:
                compile_svg(HEADER + f"svg x=$({expr});")
            self.assertEqual(error.exception.code, "E_SVG_VALUE")

    def test_budget(self):
        for snippet, limit in [
            ("Array.from({length:Infinity});", {"array": 2}),
            ("const s='x'.padStart(Infinity);", {"string": 4}),
            ("const s='aaaaa'.replace('a',\"$'$'$'\");", {"string": 10}),
            ("const a='xxx'.split('');", {"array": 2}),
            ("const a='x:x:x'.split(':');", {"array": 2}),
            ("const m=new Map();m.set(1,1).set(2,2);", {"array": 1}),
            ("const a=new Set('abc');", {"array": 2}),
            ("const f=(...xs)=>xs;f(1,2,3);", {"array": 2}),
            ("const [a,...r]='abcd';", {"array": 2}),
            ("do{}while(true);", {"steps": 30}),
            ("const a=new Set([1]);a.forEach(x=>{a.delete(x);a.add(x);});", {"steps": 100}),
            ("const a=[5,3,2,1];a.sort((x,y)=>{while(true){}return x-y;});", {"steps": 100}),
            ("const a=[1];Array.from(a,x=>a.push(x));", {"steps": 80}),
        ]:
            with self.subTest(snippet=snippet), self.assertRaises(VelaError) as error:
                compile_svg(HEADER + snippet + "svg;", limits=Limits(**limit))
            self.assertEqual(error.exception.code, "E_BUDGET")

    def test_loop_failure_rolls_back_nodes(self):
        vm = Compiler(HEADER + "svg{let i=0;do{g x=$i;i++;}while(missing());}")
        with self.assertRaises(VelaError):
            vm.compile()
        self.assertEqual(serialize(vm.document), compile_svg(HEADER + "svg;"))
