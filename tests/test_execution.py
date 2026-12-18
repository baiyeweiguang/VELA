import json
import shutil
import subprocess
import unittest
from xml.dom import minidom

from vela import Compiler, Limits, VelaError, compile_svg, format_source, serialize
from vela.svg.model import SVG

from .examples import EXAMPLE_OPTIONS, EXAMPLES
from .test_compiler import HEADER, xml

# Every case runs the submitted computation as source, including in the Node oracle.
CALCULATIONS = [
    (
        "C01",
        "function gcd(a,b){while(b){const r=a%b;a=b;b=r;}return a;}",
        "[gcd(84,30),gcd(56,21),gcd(30,0)]",
        "6,7,30",
    ),
    ("C02", "function factorial(n){return n<2?1:n*factorial(n-1);}", "factorial(6)", "720"),
    (
        "C03",
        "function even(n){return !n||odd(n-1);}function odd(n){return n>0&&even(n-1);}",
        "[even(10),odd(9),odd(0)]",
        "true,true,false",
    ),
    (
        "C04",
        "let x=1;function read(){return x;}x=2;function make(x){return ()=>x;}"
        "const a=make(1);const b=make(2);",
        "[read(),a(),b()]",
        "2,1,2",
    ),
    ("C05", "const xs=[1];const ys=xs;ys.push(2);", "xs", "1,2"),
    ("C06", "const xs=[1,2];const ys=[...xs];ys.push(3);", "xs", "1,2"),
    ("C07", "", '[1,2,3].map(x=>x*x).join(";")', "1;4;9"),
    ("C08", "", "false&&missing()", "false"),
    ("C09", "", "Math.abs(Math.sin(Math.PI))<1e-12", "true"),
    ("C10", "", "(1/3).toFixed(4)", "0.3333"),
    ("C11", "const xs=[];", "[xs.push(4,5),xs.pop(),xs.pop(),xs.pop()===undefined]", "2,5,4,true"),
    ("C12", "", "Math.round(-1.5)", "-1"),
    (
        "radix",
        "",
        "[(255).toString(16),(-42).toString(2),(35).toString(36),(64).toString(8),"
        "(10.625).toString(16),(0.1).toString(16),(-0).toString(2)]",
        "ff,-101010,z,100,a.a,0.1999999999999a,0",
    ),
    (
        "radix_coercion",
        "",
        "[(255).toString('16'),(255).toString(16.9),(35).toString(36.5),"
        "(1e21).toString(undefined),(1e-7).toString(10),NaN.toString(16),(-Infinity).toString(2)]",
        "ff,ff,z,1e+21,1e-7,NaN,-Infinity",
    ),
    (
        "spread_math",
        "const xs=[3,9,-8];",
        "[Math.max(...xs),Math.min(5,...xs,...[4,-2]),Math.max(...[]),"
        "Math.min(...[]),Math.pow(...[2,5]),Math.max(...[1,NaN]),1/Math.max(...[-0,0])]",
        "9,-8,-Infinity,Infinity,32,NaN,Infinity",
    ),
    (
        "spread_order",
        "const xs=[2,3];let calls=0;function read(){calls++;return xs;}"
        "const tuple=(a,b,c,d,e)=>[a,b,c,d,e];",
        "[tuple(1,...read(),xs.pop(),...xs,),calls,xs]",
        "1,2,3,3,2,1,2",
    ),
    (
        "spread_method",
        "const xs=[1,2];xs.push(...xs,...'a😀');",
        "[xs.length,xs.join(''),Math.max(...[1,2,3].map(x=>x*x)),(255).toString(...[16])]",
        "6,1212a😀,9,ff",
    ),
    (
        "closure",
        "const a=[];for(let i=0;i<4;i++){if(i===2){continue;}a.push(()=>i);}"
        "for(const x of [4,5]){a.push(function(){return x;});}",
        "a.map(f=>f())",
        "0,1,3,4,5",
    ),
    (
        "scope",
        "let x=3;{let x=2;x++;}function fn(x){return ()=>++x;}const f=fn(9);",
        "[x,f(),f()]",
        "3,10,11",
    ),
    ("map", "const a=[2,3,4];", "a.map((v,i,xs)=>{return v*i+xs.length;}).slice(-2)", "6,11"),
    (
        "copy",
        "const x={a:[0],b:4};const y={...x,b:1};y.a[0]+=1;y.a[1]=2;",
        "[x.a,x.b,y.b,x===y,y.a===x.a]",
        "1,2,4,1,false,true",
    ),
    ("order", "let x=1;let a=[];a.push(x++,++x);a[0]+=x*=2;", "[x,a]", "6,7,3"),
    ("short", "let x=1;if([]&&{}){x=3;}else{x=4;}", "true?x:missing()", "3"),
    ("template", "const a='😀';", "`abc${a.length}:${a[0]+a[1]}:${`x${1+1}`}`", "abc2:😀:x2"),
    (
        "numbers",
        "",
        "[(-0).toString(),1e20,1e21,1e-6,1e-7,.1+.2,(-1.25).toFixed(1)]",
        "0,100000000000000000000,1e+21,0.000001,1e-7,0.30000000000000004,-1.3",
    ),
    (
        "nan",
        "",
        "[0/0,1/-0,Number.isFinite('1'),Number.isFinite(1),Math.pow(-1,.5)]",
        "NaN,-Infinity,false,true,NaN",
    ),
    (
        "math",
        "",
        "[Math.trunc(-1.1),Math.ceil(1.2),Math.floor(-2.1),Math.max(),Math.min(),"
        "Math.atan2(0,1),Math.sin(0),Math.cos(0),Math.tan(0),Math.atan(0),Math.asin(0),Math.acos(1)]",
        "-1,2,-3,-Infinity,Infinity,0,0,1,0,0,0,0",
    ),
    (
        "operators",
        "let a=8;a/=2;a-=3;--a;let b=1;b++;",
        "[a,b,2**3**2,Number(null),Number(' 42 '),false||'ok',null===undefined]",
        "0,2,512,0,42,ok,false",
    ),
    (
        "mutate",
        "let x=1;function f(){x='two';}f();const a=['b','c'];a[2]='d';",
        "[x,a.slice(1).join(''),a[100]===undefined]",
        "two,cd,true",
    ),
    (
        "function_expression",
        "const f=function rec(n){if(n<1){return 0;}return n+rec(n-1);};",
        "f(10)",
        "55",
    ),
]


def calculate(code, expr):
    doc = xml(code + f" svg result=$(String({expr}));")
    return doc.documentElement.getAttribute("result")


class CalculationTests(unittest.TestCase):
    def test_expected(self):
        for case, code, expr, expected in CALCULATIONS:
            with self.subTest(case=case):
                self.assertEqual(calculate(code, expr), expected)

    @unittest.skipUnless(shutil.which("node"), "Node.js not installed")
    def test_node_oracle(self):
        js = ",\n".join(
            "(()=>{" + code + "return String(" + expr + ");})()" for _, code, expr, _ in CALCULATIONS
        )
        output = subprocess.check_output(["node", "-e", "console.log(JSON.stringify([" + js + "]))"])
        for (case, code, expr, _), expected in zip(CALCULATIONS, json.loads(output)):
            with self.subTest(case=case):
                self.assertEqual(calculate(code, expr), expected)

    @unittest.skipUnless(shutil.which("node"), "Node.js not installed")
    def test_radix_node_oracle(self):
        code = (
            "const values=[-255,0,1,0.1,0.5,1.25,Math.PI,5e-324,1e21,1.7976931348623157e308];"
            "const results=[];"
            "for(let r=2;r<=36;r++){for(const x of values){results.push(x.toString(r));}}"
        )
        expr = "results.join('|')"
        expected = subprocess.check_output(["node", "-p", code + expr], text=True).strip()
        self.assertEqual(calculate(code, expr), expected)

    def test_invalid_radix(self):
        for radix in ["1", "1.99", "0", "-2", "37", "NaN", "Infinity", "null", "'hex'"]:
            with self.subTest(radix=radix), self.assertRaises(VelaError) as error:
                calculate("", f"(255).toString({radix})")
            self.assertEqual(error.exception.code, "E_TYPE")
            self.assertIn("2 to 36", str(error.exception))

    def test_invalid_spread(self):
        for args in ["...", "...,1", "1,..."]:
            src = HEADER + f"svg x=$(Math.max({args}));"
            with self.subTest(args=args), self.assertRaises(VelaError) as error:
                compile_svg(src)
            self.assertEqual(error.exception.code, "E_PARSE")
            self.assertEqual(error.exception.offset, src.index("..."))
        for invalid in ["null", "undefined", "42", "true", "{x:1}", "()=>[]"]:
            src = HEADER + f"svg x=$(Math.max(1,...{invalid},missing()));"
            with self.subTest(invalid=invalid), self.assertRaises(VelaError) as error:
                compile_svg(src)
            self.assertEqual(error.exception.code, "E_TYPE")
            self.assertEqual(error.exception.offset, src.index("..."))

    def test_calculation_boundary(self):
        doc = xml('const x=32;svg r=1+2 http=http://example.org/a t="$x" n=$(x+2) c=#123;')
        e = doc.documentElement
        self.assertEqual(
            [e.getAttribute(k) for k in ("r", "http", "t", "n", "c")],
            ["1+2", "http://example.org/a", "$x", "34", "#123"],
        )

    def test_budget(self):
        self.assertEqual(
            compile_svg(HEADER + "svg x=$(Math.max(1,2));", limits=Limits(array=1)),
            compile_svg(HEADER + "svg x=2;"),
        )
        for code, opts in [
            ("while(true){}svg;", {"steps": 36}),
            ("function f(){return f();}svg x=$(f());", {"depth": 8}),
            ("macro rec(){rec();}svg{rec();}", {"depth": 8}),
            ("const a=[1,2,3];a.map(x=>x+1);svg;", {"steps": 15}),
            ("const a=[1];a.push(2);svg;", {"array": 1}),
            ("const a=[1,2];svg x=$(Math.max(...a,...a));", {"array": 3}),
            ("const a=[1,2];svg x=$(Math.max(...a,3));", {"array": 2}),
            ("svg x=$((255).toString(2));", {"string": 7}),
            ('svg x=$("😀😀");', {"string": 3}),
            ("svg{g;g;}", {"nodes": 2}),
            ("svg;", {"output": 10}),
            ("const a=[];svg;", {"allocation": 10}),
            ('let x="a";while(true){x+=x;}svg;', {"string": 100}),
        ]:
            with self.subTest(code=code), self.assertRaises(VelaError) as error:
                compile_svg(HEADER + code, limits=Limits(**opts))
            self.assertEqual(error.exception.code, "E_BUDGET")
        with self.assertRaisesRegex(VelaError, "Compilation canceled"):
            compile_svg(HEADER + "while(true){}svg;", cancel=lambda: True)


def program(name, replace=None):
    text = (EXAMPLES / f"{name}.vela").read_text()
    if replace:
        text = text.replace(*replace)
    return minidom.parseString(compile_svg(text))


class ExpansionTests(unittest.TestCase):
    def test_macro_spread_and_format(self):
        src = (
            HEADER
            + """
            macro dot(x,y,r){circle $x $y $r fill=$('#'+(255).toString(16)+'0000');}
            const pos=[10,20];
            const xs=[1,4,2];
            svg { dot(...pos, Math.max(...xs)); g ...({x:2}) x=1; }
        """
        )
        expected = compile_svg(HEADER + "svg {circle 10 20 4 fill=#ff0000; g x=1;}")
        for source in (src, format_source(src), format_source(src, compact=True)):
            self.assertEqual(compile_svg(source, strict_refs=True), expected)

    def test_reference_programs(self):
        for path in EXAMPLES.glob("*.vela"):
            with self.subTest(path=path):
                expected = path.with_suffix(".svg").read_bytes()
                options = EXAMPLE_OPTIONS.get(path.stem, {})
                source = path.read_text()
                compiler = Compiler(source, strict_refs=True, seed=42, **options)
                output = compiler.compile()
                self.assertEqual(output, expected)
                self.assertEqual(compiler.manifest(output)["vm"]["used"], "rust")
                # Cover both numeric paths during the existing formatter sweep.
                for compact in (True, False):
                    formatted = format_source(source, compact)
                    self.assertEqual(compile_svg(formatted, strict_refs=True, numeric=compact, **options), expected)
                    self.assertEqual(format_source(formatted, compact), formatted)

    def test_ticks(self):
        lines = program("dial").getElementsByTagName("line")
        self.assertEqual(len(lines), 60)
        for i, line in enumerate(lines):
            self.assertEqual(line.tagName, "line")
            self.assertEqual(line.getAttribute("y2"), "-85" if i % 5 else "-78")
            self.assertEqual(line.getAttribute("transform"), f"rotate({6 * i})")
        self.assertEqual(len(program("dial", ("ticks(60,", "ticks(12,")).getElementsByTagName("line")), 12)

    def test_recursive_branches_and_callback(self):
        for depth in (2, 5):
            dom = program("branches", ("branch(5,", f"branch({depth},"))
            self.assertEqual(len(dom.getElementsByTagName("line")), 2**depth - 1)
            self.assertEqual(len(dom.getElementsByTagName("circle")), 2**depth)
            self.assertIn(
                f"rotate(-{20 + depth})", dom.getElementsByTagName("g")[0].getAttribute("transform")
            )

    def test_geometry(self):
        coarse = program("curve", ("controls,.14,points", "controls,1,points"))
        line = coarse.getElementsByTagName("polyline")[-1]
        self.assertEqual(line.getAttribute("points"), "0 0 1.25 4.5 4 6 6.75 4.5 8 0")
        curve = program("curve")
        fine = curve.getElementsByTagName("polyline")[-1].getAttribute("points")
        self.assertEqual(len(fine.split()), 18)
        marker = curve.getElementsByTagName("animateTransform")[0]
        positions = marker.getAttribute("values").split(";")
        self.assertEqual(len(positions), 65)
        self.assertEqual(positions[::16], ["0 0", "4 6", "8 0", "4 6", "0 0"])

    def test_lexical_namespace(self):
        root = xml("""const x=7; macro dot(){circle $x 0 1;let y=10;}
            svg {g xmlns="urn:x" xmlns:p="urn:one" {
              const x=99;const y=2;macro local(){foo p:k=$y;}
              dot(); g xmlns="urn:y" xmlns:p="urn:two" {local();} bar v=$y;
            }}""").documentElement
        dot, g, bar = root.firstChild.childNodes
        self.assertEqual((dot.namespaceURI, dot.getAttribute("cx")), (SVG, "7"))
        self.assertEqual(g.firstChild.namespaceURI, "urn:x")
        self.assertEqual(g.firstChild.getAttributeNS("urn:one", "k"), "2")
        self.assertEqual(bar.getAttribute("v"), "2")

    def test_macros_and_early_returns(self):
        body = "macro a(n){if(n===0){return;} g{b(n-1);}}macro b(n){circle; a(n);}svg{a(3);}"
        self.assertEqual(len(xml(body).getElementsByTagName("circle")), 3)
        self.assertEqual(xml("macro s(){svg;} s();").documentElement.namespaceURI, SVG)

    def test_snapshot_values(self):
        doc = xml("""const pen={fill:"none",stroke:"black","stroke-width":2};
            svg{circle 20 20 10 ...pen;pen.stroke="red";rect 0 0 1 2 ...pen;
            g ...({...pen,stroke:"blue"});}""")
        self.assertEqual(
            [n.getAttribute("stroke") for n in doc.documentElement.childNodes], ["black", "red", "blue"]
        )

    def test_native_animation(self):
        dial = program("dial")
        needle = dial.getElementsByTagName("animateTransform")[0]
        ring = dial.getElementsByTagName("animate")[0]
        self.assertEqual(needle.getAttribute("values"), "-120 0 0;120 0 0;-120 0 0")
        self.assertEqual(ring.getAttribute("values"), "240;0;240")
        for node in (needle, ring):
            self.assertEqual(node.getAttribute("keyTimes"), "0;0.5;1")
            self.assertEqual(node.getAttribute("calcMode"), "spline")
            self.assertEqual(node.getAttribute("keySplines"), "0.42 0 0.58 1;0.42 0 0.58 1")
            self.assertEqual(node.getAttribute("dur"), "4s")
            self.assertEqual(node.getAttribute("repeatCount"), "indefinite")
        path = program("blink").getElementsByTagName("path")[0]
        anim = path.firstChild
        a = path.getAttribute("d")
        b = "M-21 0C-10 9 10 9 21 0C10 9 -10 9 -21 0Z"
        self.assertEqual(anim.getAttribute("values").split(";"), [a, a, b, b, a, a, b, b, a, a])
        self.assertEqual(anim.getAttribute("keyTimes"), "0;0.284;0.3;0.311;0.328;0.776;0.792;0.804;0.821;1")

    def test_transaction(self):
        snapshots = []
        source = (
            HEADER
            + """function bad(){return missing();}
            macro pair(){g id=no;circle r=$(bad());}svg{path id=ok;pair();}"""
        )
        vm = Compiler(
            source, on_step=lambda e, d: snapshots.append(serialize(d)) if e["kind"] == "node" else None
        )
        with self.assertRaises(VelaError) as exc:
            vm.compile()
        self.assertEqual(snapshots, [compile_svg(HEADER + "svg { path id=ok; }")])
        self.assertEqual(serialize(vm.document), snapshots[0])
        self.assertEqual(vm.references.ids, {"ok"})
        diagnostic = exc.exception.diagnostic(source)
        self.assertEqual([x["name"] for x in diagnostic["calls"]], ["pair", "bad"])
        self.assertEqual(diagnostic["node"]["name"], "circle")

    def test_iteration_transaction(self):
        vm = Compiler(HEADER + "svg{for(let i=0;i<3;i++){g x=$i;if(i===1){missing();}circle;}}")
        with self.assertRaises(VelaError):
            vm.compile()
        self.assertEqual(serialize(vm.document), compile_svg(HEADER + "svg{g x=0;circle;}"))

    def test_diagnostics(self):
        cases = {
            "E_VERSION": ["!vela invalid;svg;"],
            "E_PARSE": [
                "svg {",
                "svg {rect 1 2 3 4 5;}",
                "svg {stop 0 stop-color=red 1;}",
                "svg {rect 1 ...({width:2}) 3;}",
                "svg x=$a+2;",
                "function f(){return\n1;}svg;",
            ],
            "E_UNINITIALIZED": [
                "let x=x;svg;",
                "svg{x();macro x(){g;}}",
                "let a=1;{const y=a;let a=2;}svg;",
            ],
            "E_NAME": ["const x=1;let x=2;svg;", "function x(){} macro x(){}svg;", "svg x=$missing;"],
            "E_CONTROL_FLOW": [
                "if(false){break;}svg;",
                "while(false){macro f(){continue;}}svg;",
                "for(;;){function f(){break;}}svg;",
                "return;",
            ],
            "E_MACRO_CONTEXT": [
                "macro m(){return 2;}svg;",
                "macro m(){}svg n=$(m());",
                "macro m(){}function f(){m();}f();svg;",
                "macro m(){}const a=m;svg;",
            ],
            "E_NAMESPACE": ["svg p:a=1;", 'svg xmlns:xml="urn:bad";'],
            "E_TYPE": ["const a=1;a=2;svg;", "const a=1;svg ...a;", "svg x=$(null.x);"],
            "E_UNSUPPORTED": [
                "const a=[,];svg;",
                "const a=[1,,2];svg;",
                "const a={__proto__:1};svg;",
                "const a=[];a.length=0;svg;",
                "const a=[];a[-1]=0;svg;",
                "const a=[];a[2]=3;svg;",
                'const a=[];a["x"]=3;svg;',
                "svg x=$(Math.randomInt(5));",
                "Date.now();svg;",
                "Math.PI=2;svg;",
                "var a=1;svg;",
                "delete x;svg;",
                "svg x=$(1==1);",
                "eval('hi');svg;",
                "svg x=$([1].copyWithin(0,1));",
                "const x=new Function();svg;",
            ],
            "E_SVG_VALUE": [
                f"svg x=$({v});"
                for v in ["{}", "[]", "null", "undefined", "true", "1/0", "NaN", "x=>x"]
            ],
            "E_DUP_ATTR": [
                "svg {stop 0 offset=1;}",
                "svg {rect 1 2 ...({y:3});}",
                "const a={r:1};svg{circle 1 2 3 ...a;}",
                'svg ...({"xmlns:a":"urn:x","a:k":1}) xmlns:b=urn:x b:k=2;',
            ],
            "E_XML": [
                "",
                "svg;svg;",
                "!text data;svg;",
                "macro a(){svg;svg;}a();",
                '!text $("a");svg;',
                'svg{!comment $("--");}',
                'svg{!pi t "?>";}',
                r'svg a="\u0001";',
                'svg{!cdata "]]>";}',
                "macro m(){g;}m();",
            ],
            "E_REFERENCE": ["macro m(){g id=d;}svg{m();m();}", "svg{use #no;}"],
        }
        for code, items in cases.items():
            for body in items:
                with self.subTest(expected=code, body=body):
                    with self.assertRaises(VelaError) as exc:
                        compile_svg(body if code == "E_VERSION" else HEADER + body, strict_refs=True)
                    self.assertEqual(exc.exception.code, code, str(exc.exception))
