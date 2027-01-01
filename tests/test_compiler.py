import json
import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.dom import Node, minidom

from vela import Compiler, VelaError, compile_svg, parse
from vela.svg.model import SVG
from vela.svg.structure import SIGNATURES

from .examples import EXAMPLES, EXAMPLE_OPTIONS

HEADER = "vela! 0.2;\n"


def tree(node):
    """Include prefixes, expanded names, declarations, PI, comments and CDATA."""
    attrs = ()
    if node.attributes:
        attrs = sorted((a.namespaceURI or "", a.nodeName, a.value) for a in node.attributes.values())
    return (
        node.nodeType,
        node.namespaceURI,
        node.nodeName,
        node.nodeValue,
        attrs,
        [tree(n) for n in node.childNodes],
    )


def xml(source):
    return minidom.parseString(compile_svg(HEADER + source))


class StructureTests(unittest.TestCase):
    def test_reference_trees(self):
        files = sorted(EXAMPLES.glob("*.vela"))
        self.assertGreaterEqual(len(files), 8)
        for path in files:
            source = path.read_bytes().decode()
            with self.subTest(path=path.name):
                parser = Compiler(source, strict_refs=True, **EXAMPLE_OPTIONS.get(path.stem, {}))
                reference = path.with_suffix(".svg").read_bytes()
                output = parser.compile()
                self.assertTrue(parser.source.startswith(f"vela! {parser.version};"))
                self.assertEqual(
                    tree(minidom.parseString(output)), tree(minidom.parseString(reference))
                )
                self.assertEqual(parser.references.pending, {})
                self.assertEqual(parser.references.duplicates, [])

    def test_signatures(self):
        self.assertEqual(len(SIGNATURES), 17)
        for tag, names in SIGNATURES.items():
            args = [f"+0{i}.00" for i in range(len(names))]
            for n in range(len(names) + 1):
                with self.subTest(tag=tag, positional=n):
                    named = [f"{k}={v}" for k, v in zip(names[n:], args[n:])]
                    fields = " ".join(args[:n] + named[::-1])
                    elem = xml(f"svg! {{ {tag}! {fields}; }}").documentElement.firstChild
                    self.assertEqual(dict(elem.attributes.items()), dict(zip(names, args)))
            src = HEADER + f"svg! {{ {tag}! {' '.join(args)} extra; }}"
            with self.subTest(tag=tag), self.assertRaisesRegex(VelaError, "accepts at most") as error:
                parse(src)
            self.assertEqual(error.exception.offset, src.index("extra"))

    def test_mixed_gradient_and_spread(self):
        src = """vela! 0.3;
        const size={height:4,width:3};
        let i=0;
        svg! {
          linearGradient! id=sky x1=0 y1=0 x2=0 y2=1 {
            stop! 0 stop-color=#f5fbff;
            stop! 1 stop-color=#c2dff2;
          }
          rect! $(++i) ...$size y=$(++i) fill="url(#sky)";
        }"""
        self.assertEqual(
            compile_svg(src, strict_refs=True).decode(),
            f'<svg xmlns="{SVG}"><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">'
            '<stop offset="0" stop-color="#f5fbff"/><stop offset="1" stop-color="#c2dff2"/>'
            '</linearGradient><rect x="1" height="4" width="3" y="2" fill="url(#sky)"/></svg>',
        )

    def test_namespace_scope(self):
        doc = xml(f'''s:svg! xmlns:s="{SVG}" xmlns:a="urn:one" {{
          a:图形! 属性="✓" a:属性=1;
          s:circle! 1 r=3 cy=2 xmlns:s="{SVG}" xml:space=preserve;
          circle! r=8;
          a:元素! a:value=2 xmlns:a="urn:two";
          a:元素!;
          s:g! xmlns="{SVG}" {{ g! xmlns="" {{ circle!; }} circle! 1 2 3; }}
        }}''')
        root = doc.documentElement
        self.assertFalse(root.hasAttribute("xmlns"))
        item, circle, plain, inner, outer, group = root.childNodes
        self.assertEqual(item.getAttributeNS("urn:one", "属性"), "1")
        self.assertEqual(item.getAttributeNS(None, "属性"), "✓")
        self.assertEqual(circle.getAttribute("cy"), "2")
        self.assertIsNone(plain.namespaceURI)
        self.assertEqual(inner.namespaceURI, "urn:two")
        self.assertEqual(outer.namespaceURI, "urn:one")
        self.assertIsNone(group.firstChild.firstChild.namespaceURI)
        self.assertEqual(group.lastChild.namespaceURI, SVG)

    def test_named_override_order_and_origin(self):
        for element in ("svg! a=2 a=3;", "svg! {g! id=shadowed id=target;}",
                        "svg! {use! href=#missing href=#target;}"):
            with self.subTest(element=element), self.assertRaises(VelaError) as caught:
                compile_svg(HEADER + element)
            self.assertEqual(caught.exception.code, "E_DUP_ATTR")
        src = HEADER + """
        const lineArt={"stroke-width":2.8,fill:"none"};
        let i=0;
        svg! ...$({a:2}) a=3 {
          g! ...$lineArt stroke=gold stroke-width=2.2;
          g! fill=red ...$lineArt ...$({fill:"blue"}) data-i=$(++i) ...$({"data-i":++i});
          g! xmlns:p="urn:x" p:a=1 ...$({"p:a":2});
          use! ...$({href:"#missing"}) href=#target;
          g! ...$({id:"shadowed"}) id=target;
          g! id=shadowed;
        }"""
        vm = Compiler(src, strict_refs=True, strict_svg=True)
        self.assertEqual(
            vm.compile().decode(),
            f'<svg xmlns="{SVG}" a="3"><g stroke-width="2.2" fill="none" stroke="gold"/>'
            '<g fill="blue" stroke-width="2.8" data-i="2"/><g xmlns:p="urn:x" p:a="2"/>'
            '<use href="#target"/><g id="target"/><g id="shadowed"/></svg>',
        )
        attrs = vm.document.nodes[0].children[0].attributes
        self.assertEqual(attrs[0].offset, src.index("stroke-width=2.2"))

    def test_no_defaults_or_rewrites(self):
        source = """svg! "-25 1 1e2 50" {
          circle! r=03.0px;
          circle! 1 2;
          rect! 3 height=50%;
          g! opacity=.5 { path! "M-1.0-2e-3z" fill=#fff; }
          use! #later opacity=.25;
        }"""
        self.assertEqual(
            compile_svg(HEADER + source).decode(),
            f'<svg xmlns="{SVG}" viewBox="-25 1 1e2 50"><circle r="03.0px"/>'
            '<circle cx="1" cy="2"/><rect x="3" height="50%"/>'
            '<g opacity=".5"><path d="M-1.0-2e-3z" fill="#fff"/></g>'
            '<use href="#later" opacity=".25"/></svg>',
        )

    def test_escaping(self):
        value = '\t\n\r&"<>]]>\r\n &amp; e\u0301 😀'
        quoted = json.dumps(value)
        elem = xml(f"svg! data-x={quoted} {{ characters! {quoted}; }}").documentElement
        self.assertEqual(elem.getAttribute("data-x"), value)
        self.assertEqual(elem.firstChild.data, value)
        self.assertEqual(xml('svg! { characters! "]]"; characters! ">"; }').documentElement.firstChild.data, "]]>")

    def test_raw_text_context(self):
        doc = xml('let a=1; svg! { g! {a|=2;} text! $a 5 ...$({fill:"red"}) {|$a <g/> &|} }')
        label = doc.documentElement.lastChild
        self.assertEqual(dict(label.attributes.items()), {"x": "3", "y": "5", "fill": "red"})
        self.assertEqual(label.firstChild.data, "$a <g/> &")
        for body, code in (
            ("{|outside|}", "E_PARSE"),
            ("animate! opacity 1s;", "E_UNSUPPORTED"),
            ("title! {|inside|};", "E_PARSE"),
            ("text! {|\x00|}", "E_XML"),
            ("style! {|.x{fill:url(#lost)}|}", "E_REFERENCE"),
        ):
            with self.subTest(body=body), self.assertRaises(VelaError) as error:
                compile_svg(HEADER + "svg! {" + body + "}", strict_refs=True)
            self.assertEqual(error.exception.code, code)

    def test_unclosed_raw_text(self):
        src = HEADER + "svg! { if (false) { text! {==|abc|=} } }"
        with self.assertRaises(VelaError) as error:
            parse(src)
        self.assertEqual(error.exception.code, "E_PARSE")
        self.assertEqual(error.exception.offset, src.index("{==|"))
        self.assertIn("|==}", str(error.exception))

    def test_mixed(self):
        doc = xml(r'''pi! stylesheet "abc"; svg! {
          characters! " "; comment! "a"; tspan! 2 4; cdata! "a < b"; characters! "\n"; pi! ok "";
          script! { characters! """
  const a = "\n";
"""; }
        } comment! "end";''')
        self.assertEqual(doc.firstChild.target, "stylesheet")
        self.assertEqual(doc.lastChild.data, "end")
        items = doc.documentElement.childNodes
        self.assertEqual(
            [n.nodeType for n in items],
            [
                Node.TEXT_NODE,
                Node.COMMENT_NODE,
                Node.ELEMENT_NODE,
                Node.CDATA_SECTION_NODE,
                Node.TEXT_NODE,
                Node.PROCESSING_INSTRUCTION_NODE,
                Node.ELEMENT_NODE,
            ],
        )
        self.assertEqual(items[-1].firstChild.data, '\n  const a = "\\n";\n')

    def test_raw_document(self):
        payload = (
            '<?xml version="1.0" encoding="ISO-8859-1"?>\r\n'
            '<!DOCTYPE svg [<!ENTITY msg "café">]><svg>&msg;</svg>'
        )
        self.assertEqual(
            compile_svg(HEADER + "raw-svg! " + json.dumps(payload) + ";"), payload.encode("iso-8859-1")
        )
        with self.assertRaises(VelaError):
            compile_svg(HEADER + 'raw-svg! """<?xml version="1.0" encoding="unknown-a"?>""";')

    def test_deep_nesting(self):
        doc = compile_svg(HEADER + "svg! {" + "g! {" * 1500 + "circle!;" + "}" * 1501)
        self.assertEqual(doc.count(b"</g>"), 1500)

    def test_rejections(self):
        for case in [
            "",
            "svg!;",
            "vela! ; svg!;",
            "vela! 1 svg;",
            "vela! 1.2 svg;",
            'vela! "1.2"; svg!;',
            *[
                HEADER + body
                for body in [
                    "g!;",
                    "svg!; svg!;",
                    "svg! {};",
                    "svg! {",
                    "svg",
                    "svg!; }",
                    'svg! xmlns="";',
                    'svg! xmlns="urn:other";',
                    "svg! 300 200;",
                    "svg! { circle! 1 2 3 r=4; }",
                    "svg! { circle! cx=1 2 3; }",
                    "svg! { g! test; }",
                    'svg! { circle! 1 2 3 xmlns="urn:other"; }',
                    'svg! { "s" }',
                    "svg! { 7; }",
                    "svg! p:a=3;",
                    "svg! { a:b:c; }",
                    "svg! { ☃; }",
                    'svg! xmlns:p="";',
                    'svg! xmlns:xmlns="urn:x";',
                    'svg! xmlns:xml="urn:x";',
                    'svg! xmlns="http://www.w3.org/2000/xmlns/";',
                    'svg! xmlns:a="urn:x" a:i=1 b:i=2 xmlns:b="urn:x";',
                    'svg! xmlns:a="urn:x" xmlns:a="urn:y";',
                    "svg! { xmlns:bad; }",
                    'svg! { comment! "x-"; }',
                    'comment! "--"; svg!;',
                    'pi! Xml "x"; svg!;',
                    'svg! { pi! x "?>"; }',
                    'svg! { cdata! "]]>"; }',
                    'cdata! "x"; svg!;',
                    r'comment! "\r"; svg!;',
                    r'svg! { characters! "\u0000"; }',
                    r'svg! a="\ud800";',
                    'svg! { !abc ""; }',
                    '"abc"; svg!;',
                    'svg! { raw-svg! ""; }',
                    'svg!; raw-svg! "";',
                    'raw-svg! ""; svg!;',
                    'comment! ""; raw-svg! "";',
                    "svg! fill=url(#x);",
                    "svg! a=颜色;",
                    "svg! a=;",
                    'svg! a="',
                    'svg! a="""oops;',
                    r'svg! a="\q";',
                    "svg! { /* test\n }",
                ]
            ],
        ]:
            with self.subTest(case=case), self.assertRaises(VelaError):
                compile_svg(case)


class StepTests(unittest.TestCase):
    def test_pending(self):
        parser = Compiler(
            HEADER
            + '''svg! xmlns:q="http://www.w3.org/1999/xlink" {
          use! #dot fill="url(#grad)" data-note="url(#ignore)";
          use! q:href=#dot;
          use! #trigger mask="url(#intro)";
          style! {|.a { mask: url( '#m' ); content:"url(#skip)" } /* url(#no) */|}
          g! id=dot { mask! id=m; }
          rect! id=trigger; mask! id=intro; linearGradient! id=grad;
          image! href="other.svg#external";
        }'''
        )
        states = []
        parser.on_step = lambda e, _: states.append((e["kind"], e["name"], e["pending"]))
        parser.compile()
        self.assertIn(("node", "use", ["dot", "grad"]), states)
        self.assertIn(("node", "style", ["dot", "grad", "intro", "m", "trigger"]), states)
        self.assertIn(("node", "g", ["grad", "intro", "trigger"]), states)
        self.assertEqual(states[-1], ("document", "", []))

    def test_syntax_before_execution(self):
        for tail in (' path! "M1', " circle! 1 2 3", ' "abc"', " @bad;", " rect! 10;"):
            with self.subTest(tail=tail), self.assertRaises(VelaError):
                parse(HEADER + "svg! { g! { use! #x;" + tail)


class CliTests(unittest.TestCase):
    def cli(self, text, *args):
        return subprocess.run(
            [sys.executable, "-m", "vela", *args], input=text.encode(), capture_output=True
        )

    def test_english_diagnostics_preserve_source_text(self):
        line = 'svg! { text! {|琴键|} circle! 1 2 3 r=5; }'
        result = self.cli(HEADER + line, "check", "--json-errors")
        self.assertEqual(result.returncode, 1)
        error = json.loads(result.stderr)
        self.assertEqual(error["code"], "E_DUP_ATTR")
        self.assertIn("conflicts with a positional argument", error["message"])
        self.assertEqual(error["snippet"], line)
        self.assertEqual(error["column"], line.index("r=5") + 1)
        self.assertIn(b"Trace a compiled SVG element", self.cli("", "--help").stdout)

    def test_budget_units(self):
        for options, steps, allocation in (
            ([], None, 4 * 1024**3),
            (["--max-steps", "3M", "--max-allocation", "5M"], 3_000_000, 5 * 1024**2),
            (["--max-steps", "3000", "--max-allocation", "50000"], 3000, 50000),
        ):
            with self.subTest(options=options):
                result = self.cli(HEADER + "svg!;", "check", "--manifest", "-", *options)
                self.assertEqual(result.returncode, 0, result.stderr)
                limits = json.loads(result.stdout)["limits"]
                self.assertEqual((limits["steps"], limits["allocation"]), (steps, allocation))

    def test_budget_diagnostic_keeps_exact_counts(self):
        result = self.cli(
            HEADER + 'const s="x".repeat(300000);svg!;',
            "check", "--max-allocation", "1M", "--json-errors",
        )
        self.assertEqual(result.returncode, 1)
        error = json.loads(result.stderr)
        self.assertEqual(error["code"], "E_BUDGET")
        self.assertIn("1M", error["message"])
        self.assertEqual(error["budget"]["limit"], 1024**2)
        self.assertGreater(error["budget"]["used"], 1024**2)

    def test_invalid_budget_suffix(self):
        for flag, value in (("--max-steps", "2MM"), ("--max-allocation", "M"), ("--max-nodes", "2M")):
            with self.subTest(flag=flag):
                result = self.cli(HEADER + "svg!;", "check", flag, value)
                self.assertEqual(result.returncode, 2)
                self.assertIn(flag.encode(), result.stderr)

    def test_output_and_check(self):
        text = HEADER + "svg! { circle! r=5; }"
        self.assertEqual(self.cli(text, "export", "-o", "-").stdout, compile_svg(text))
        self.assertEqual(self.cli(text, "check").stdout, b"")
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "valid.vela"
            path.write_text(text)
            out = path.with_suffix(".svg")
            self.assertEqual(self.cli("", "export", str(path), "-o", str(out)).returncode, 0)
            self.assertEqual(out.read_bytes(), compile_svg(text))
            result = self.cli(HEADER + "svg! {\r\n  circle! 1 2 3 r=5; }", "export", "-o", str(out))
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"<stdin>:3:17: error:", result.stderr)
            self.assertIn(b"^", result.stderr)
            self.assertEqual(out.read_bytes(), compile_svg(text))

    def test_unresolved(self):
        text = HEADER + "svg! { use! #missing; }"
        result = self.cli(text, "check", "--steps")
        self.assertEqual(result.returncode, 0)
        self.assertIn(b"warning", result.stderr)
        self.assertIn(b"Unresolved reference #missing", result.stderr)
        self.assertEqual(json.loads(result.stdout.splitlines()[-1])["pending"], ["missing"])
        for source in [text, HEADER + "svg! { g! id=a; g! id=a; }"]:
            result = self.cli(source, "export", "--strict-refs")
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
