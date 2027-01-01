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
        "contour",
        "const upper=[[0,0],[1,0]];const lower=[[0,2],[1,2]];"
        "const path=upper.concat(lower.slice().reverse());const copy=path.concat();",
        "[path.join('/'),lower.join('/'),copy!==path,copy.reverse()===copy,copy[3]===upper[0]]",
        "0,0/1,0/1,2/0,2,0,2/1,2,true,true,true",
    ),
    (
        "flat_depth",
        "const p=[1,[2,[3,[4]]]];const depths=[undefined,null,-1,NaN,0,1.9,'2',Infinity];",
        "[depths.map(d=>p.flat(d).length),p.flat().join('/'),p.flat(0)!==p,p.flat(0)[1]===p[1]]",
        "3,2,2,2,2,3,4,4,1/2/3,4,true,true",
    ),
    (
        "flatten_shared",
        "const block=[[3,4]];const cycle=[1];cycle.push(cycle);const a=cycle.flat(2);",
        "[[block,block].flat(Infinity),a.length,a[3]===cycle]",
        "3,4,3,4,4,true",
    ),
    (
        "flatMap_immediate",
        "const buf=[];const xs=[3,5,7];"
        "const out=xs.flatMap((x,i,a)=>{a.push(8);buf[0]=x+i;return buf;});",
        "[out,xs.length,[0,1,2].flatMap(x=>x?[[x,x]]:[]).map(Array.isArray)]",
        "3,6,9,6,true,true",
    ),
    (
        "arrays_only",
        "const s=new Set([1,2]);const it=s.keys();const a=[].concat('xy',s,it,[3,[4]]);",
        "[a.length,a[0],a[1]===s,a[2]===it,a.map(Array.isArray),Array.isArray({length:1}),"
        "[s].flatMap(x=>x)[0]===s,[it].flat(Infinity)[0]===it,[...it]]",
        "5,xy,true,true,false,false,false,false,true,false,true,true,1,2",
    ),
    (
        "array_iterators",
        "const a=['x','y'];const it=a.entries();const first=it.next();a[1]='Y';a.push('z');"
        "const rest=Array.from(it);a.push('w');const keys=a.keys();const [k]=keys;",
        "[first.value,first.done,rest,it.next().done,k,...keys,...a.values()]",
        "0,x,false,1,Y,2,z,true,0,1,2,3,x,Y,z,w",
    ),
    (
        "array_lookup",
        "const a=[1,4,9];const check=(x,i,t)=>x===4&&i===1&&t===a;",
        "[a.find(check),a.findIndex(check),a.some(check),a.every(x=>x>0),"
        "a.find(x=>false)===undefined,a.findIndex(x=>false),[].some(check),[].every(check)]",
        "4,1,true,true,true,-1,false,true",
    ),
    (
        "short_circuit",
        "const a=[1,2];const ok=x=>x===1||missing();const no=x=>x!==1&&missing();",
        "[a.find(ok),a.findIndex(ok),a.some(ok),a.every(no)]",
        "1,0,true,false",
    ),
    (
        "callback_mutation",
        "const a=[1,2,3];const b=a.slice();const c=a.slice();"
        "const k=a.findIndex((x,i,t)=>{t.pop();return x===undefined;});"
        "const first=b.find((x,i,t)=>{t[i]=9;return x;});"
        "const rest=c.flatMap((x,i,t)=>{t.pop();return x;});",
        "[k,first,b,rest]",
        "2,1,9,2,3,1,2",
    ),
    (
        "same_value_zero",
        "const o={};const a=[o,NaN,1,-0];",
        "[a.includes(o),a.includes({}),a.includes(NaN),a.includes(0),a.includes(true),"
        "a.includes(1,-2),a.includes(1,-1),a.includes(o,-Infinity),a.includes(0,Infinity),"
        "a.includes(o,NaN),a.includes(1,2.9)]",
        "true,false,true,true,false,true,false,true,false,true,true",
    ),
    (
        "relative_index",
        "const a=['x','y'];",
        "[a.at(),a.at('1'),a.at(-1.9),a.at(-2),a.at(-3),a.at(2),a.at(NaN),a.at(Infinity),[].at(0)]",
        "x,y,y,x,,,x,,",
    ),
    (
        "from_entries",
        "const m=new Map([['z',1],[2,4],['2',9]]);"
        "const o=Object.fromEntries(m);const p=Object.fromEntries([['x'],{0:'y',1:3}]);"
        "const q=Object.fromEntries(['a','b'].entries());",
        "[Object.keys(o),Object.values(o),Object.keys(p),p.x===undefined,p.y,q[1]]",
        "2,z,9,1,x,y,true,3,b",
    ),
    (
        "computed_properties",
        "let i=0;const key='fill';const base={fill:'red'};"
        "const o={...base,[key]:'blue',[++i]:i++,[i]:3};"
        "const {[key]:paint,[1]:one,...rest}=o;let chosen;({[key]:chosen}=o);"
        "const get=(k,{[k]:v=0}={})=>v;",
        "[paint,chosen,one,i,Object.keys(rest),get('fill',o),get('x'),base.fill]",
        "blue,blue,1,2,2,blue,0,red",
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
                source = HEADER + code + "svg! result=$(String(" + expr + "));"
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
              circle! $x $y $r ...$attrs;
              if(labels.length){text! $x $y { characters! $(labels.join(" ")); }}
            }
            const points=new Map([["a",[1,2]],["b",[4,5]]]);
            svg! {
              for(const [k,p] of points){
                switch(k){
                  case "a": dot(p,{fill:"red"},"x",k);break;
                  default: dot(p);
                }
              }
              "switch"! {g!;}
            }
        """
        )
        expected = HEADER + 'svg!{circle! 1 2 3 fill=red;text! 1 2{characters! "x a";}circle! 4 5 3;"switch"!{g!;}}'
        self.assertEqual(compile_svg(src), compile_svg(expected))

    def test_point_grid_and_attributes(self):
        src = (
            HEADER
            + """
            const key="stroke";
            const options={fill:"navy",[key]:undefined};
            const attrs=Object.fromEntries(Object.entries(options).filter(([,v])=>v!==undefined));
            const grid=[10,30].flatMap(x=>[20,40].map(y=>[x,y]));
            macro dots({r=3,...pen}={},...points) {
              for (const [i,[x,y]] of points.entries()) {
                circle! $x $y $(r+i) ...$pen;
              }
            }
            svg! { dots(attrs,...grid); }
        """
        )
        expected = (
            HEADER
            + """svg!{
            circle! 10 20 3 fill=navy; circle! 10 40 4 fill=navy;
            circle! 30 20 5 fill=navy; circle! 30 40 6 fill=navy;
        }"""
        )
        self.assertEqual(compile_svg(src, strict_refs=True), compile_svg(expected))

    def test_deep_flat(self):
        src = "let a=[1];for(let i=0;i<2500;i++){a=[a];}"
        self.assertEqual(calculate(src, "a.flat(Infinity)[0]"), "1")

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
                "const x={['attr']};",
                "const {[1]}={};",
                "const [...a,b]=[];",
                "const f=(...a,)=>a;",
                "const {a};",
                "const v=1??2||3;",
                "const v=1&&2??3;",
                "switch(1){default:default:}",
            ],
            "E_CONTROL_FLOW": ["switch(1){case 1:continue;}", "switch(0){case 1:function f(){break;}}"],
            "E_MACRO_CONTEXT": [
                "macro dot(x){circle! $x 0 3;}[1].flatMap(dot);",
                "macro dot(x){circle! $x 0 3;}[1].forEach(x=>dot(x));",
            ],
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
                "const a={['__'+'proto__']:1};",
                "const {['__proto__']:x}={};",
                "Object.fromEntries([['__proto__',1]]);",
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
                "[].flatMap(5);",
                "[].some();",
                "[].every(1);",
                "[].find(null);",
                "[].findIndex([]);",
                "Object.fromEntries(null);",
                "Object.fromEntries({a:1});",
                "Object.fromEntries(['ab']);",
                "Array.from(null);",
                "Object.keys(null);",
                "const o=null;const a=(o?.a).b;",
                "const a=({})?.a.b;",
                "const o={f:3};o.f?.();",
            ],
        }.items():
            for snippet in examples:
                with self.subTest(snippet=snippet), self.assertRaises(VelaError) as error:
                    compile_svg(HEADER + snippet + "svg!;")
                self.assertEqual(error.exception.code, code, snippet)

    def test_reject_svg_objects(self):
        for expr in ["[1].sort()", "[1].entries()", "new Map()", "new Set()", "new Set().keys()"]:
            with self.subTest(expr=expr), self.assertRaises(VelaError) as error:
                compile_svg(HEADER + f"svg! x=$({expr});")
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
            ("[1,2].concat(3);", {"array": 2}),
            ("[[1,2],[3]].flat();", {"array": 2}),
            ("[1,2].flatMap(x=>[x,x]);", {"array": 2}),
            ("for(const pair of [1].entries()){}", {"array": 1}),
            ("const a=[];a.push(a);a.flat(Infinity);", {"steps": 200}),
            ("const a=[];a.push(a);a.flat(1000);", {"allocation": 2048}),
            ("const a=[1];for(const i of a.keys()){a.push(i);}", {"steps": 100}),
            ("const a=[1,2,3];while(a.includes(3)){a.reverse();}", {"steps": 100}),
            ("const o=Object.fromEntries([[1,2],[3,4]]);o[5]=6;", {"array": 2}),
        ]:
            with self.subTest(snippet=snippet), self.assertRaises(VelaError) as error:
                compile_svg(HEADER + snippet + "svg!;", limits=Limits(**limit))
            self.assertEqual(error.exception.code, "E_BUDGET")

    def test_loop_failure_rolls_back_nodes(self):
        vm = Compiler(HEADER + "svg!{let i=0;do{g! x=$i;i++;}while(missing());}")
        with self.assertRaises(VelaError):
            vm.compile()
        self.assertEqual(serialize(vm.document), compile_svg(HEADER + "svg!;"))
