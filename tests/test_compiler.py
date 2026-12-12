import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from xml.dom import Node, minidom

from vela import Parser, VelaError, compile_svg, parse, serialize
from vela.model import SVG
from vela.structure import SIGNATURES

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"
HEADER = "!vela 0.1;\n"


def tree(node):
    """Include prefixes, expanded names, declarations, PI, comments and CDATA."""
    attrs = ()
    if node.attributes:
        attrs = sorted((a.namespaceURI or "", a.nodeName, a.value)
                       for a in node.attributes.values())
    return (node.nodeType, node.namespaceURI, node.nodeName, node.nodeValue, attrs,
            [tree(n) for n in node.childNodes])


def xml(source):
    return minidom.parseString(compile_svg(HEADER + source))


class StructureTests(unittest.TestCase):
    def test_reference_trees(self):
        files = sorted(EXAMPLES.glob("*.vela"))
        self.assertGreaterEqual(len(files), 8)
        for path in files:
            with self.subTest(path=path.name):
                parser = Parser(path.read_bytes().decode())
                output = serialize(parser.parse())
                reference = path.with_suffix(".svg").read_bytes()
                self.assertEqual(tree(minidom.parseString(output)), tree(minidom.parseString(reference)))
                self.assertEqual(parser.references.pending, {})
                self.assertEqual(parser.references.duplicates, [])

    def test_signatures(self):
        self.assertEqual(len(SIGNATURES), 22)
        for tag, names in SIGNATURES.items():
            with self.subTest(tag=tag):
                args = [f"+0{i}.00" for i in range(len(names))]
                elem = xml(f"svg {{ {tag} {' '.join(args)}; }}").documentElement.firstChild
                self.assertEqual(dict(elem.attributes.items()), dict(zip(names, args)))
                with self.assertRaises(VelaError):
                    parse(HEADER + f"svg {{ {tag} {' '.join(args)} extra; }}")

    def test_namespace_scope(self):
        doc = xml(f'''s:svg xmlns:s="{SVG}" xmlns:a="urn:one" {{
          a:图形 属性="✓" a:属性=1;
          s:circle 1 2 3 xmlns:s="{SVG}" xml:space=preserve;
          circle r=8;
          a:元素 a:value=2 xmlns:a="urn:two";
          a:元素;
          s:g xmlns="{SVG}" {{ g xmlns="" {{ circle; }} circle 1 2 3; }}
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

    def test_no_defaults_or_rewrites(self):
        source = '''svg "-25 1 1e2 50" {
          circle r=03.0px;
          g opacity=.5 { path "M-1.0-2e-3z" fill=#fff; }
          animateMotion dur=1s { mpath href=#later; }
          animate opacity values="0;.25;1" keyTimes="0;0.3;1" fill=freeze;
        }'''
        self.assertEqual(compile_svg(HEADER + source).decode(),
                         f'<svg xmlns="{SVG}" viewBox="-25 1 1e2 50"><circle r="03.0px"/>'
                         '<g opacity=".5"><path d="M-1.0-2e-3z" fill="#fff"/></g>'
                         '<animateMotion dur="1s"><mpath href="#later"/></animateMotion>'
                         '<animate attributeName="opacity" values="0;.25;1" keyTimes="0;0.3;1" fill="freeze"/></svg>')

    def test_escaping(self):
        value = '\t\n\r&"<>]]>\r\n &amp; e\u0301 😀'
        quoted = json.dumps(value)
        elem = xml(f'svg data-x={quoted} {{ {quoted}; }}').documentElement
        self.assertEqual(elem.getAttribute("data-x"), value)
        self.assertEqual(elem.firstChild.data, value)
        self.assertEqual(xml('svg { "]]"; ">"; }').documentElement.firstChild.data, "]]>")

    def test_mixed(self):
        doc = xml(r'''!pi stylesheet "abc"; svg {
          " "; !comment "a"; tspan 2 4; !cdata "a < b"; "\n"; !pi ok "";
          script { """
  const a = "\n";
"""; }
        } !comment "end";''')
        self.assertEqual(doc.firstChild.target, "stylesheet")
        self.assertEqual(doc.lastChild.data, "end")
        items = doc.documentElement.childNodes
        self.assertEqual([n.nodeType for n in items], [
            Node.TEXT_NODE, Node.COMMENT_NODE, Node.ELEMENT_NODE, Node.CDATA_SECTION_NODE,
            Node.TEXT_NODE, Node.PROCESSING_INSTRUCTION_NODE, Node.ELEMENT_NODE])
        self.assertEqual(items[-1].firstChild.data, '\n  const a = "\\n";\n')

    def test_raw_document(self):
        payload = ('<?xml version="1.0" encoding="ISO-8859-1"?>\r\n'
                   '<!DOCTYPE svg [<!ENTITY msg "café">]><svg>&msg;</svg>')
        self.assertEqual(compile_svg(HEADER + "!raw-svg " + json.dumps(payload) + ";"),
                         payload.encode("iso-8859-1"))
        with self.assertRaises(VelaError):
            compile_svg(HEADER + '!raw-svg """<?xml version="1.0" encoding="unknown-a"?>""";')

    def test_deep_nesting(self):
        doc = compile_svg(HEADER + "svg {" + "g {" * 1500 + "circle;" + "}" * 1501)
        self.assertEqual(doc.count(b"</g>"), 1500)

    def test_rejections(self):
        for case in [
            "", "svg;", "!vela 0.2; svg;", "!vela 0.1 svg;", '!vela "0.1"; svg;',
            *[HEADER + body for body in [
                "g;", "svg; svg;", "svg {};", "svg {", "svg", "svg; }", 'svg xmlns="";',
                'svg xmlns="urn:other";', 'svg { circle 1 2; }', "svg 300 200;",
                "svg { circle 1 2 3 r=4; }", "svg { circle cx=1 2 3; }", "svg { g test; }",
                'svg { circle 1 2 3 xmlns="urn:other"; }', 'svg { "s" }', 'svg { 7; }',
                'svg a=2 a=3;', "svg p:a=3;", "svg { a:b:c; }", "svg { ☃; }",
                'svg xmlns:p="";', 'svg xmlns:xmlns="urn:x";', 'svg xmlns:xml="urn:x";',
                'svg xmlns="http://www.w3.org/2000/xmlns/";',
                'svg xmlns:a="urn:x" a:i=1 b:i=2 xmlns:b="urn:x";',
                'svg xmlns:a="urn:x" xmlns:a="urn:y";', "svg { xmlns:bad; }",
                'svg { !comment "x-"; }', '!comment "--"; svg;', '!pi Xml "x"; svg;',
                'svg { !pi x "?>"; }', 'svg { !cdata "]]>"; }', '!cdata "x"; svg;',
                r'!comment "\r"; svg;', r'svg { "\u0000"; }', r'svg a="\ud800";',
                'svg { !abc ""; }', '"abc"; svg;', 'svg { !raw-svg ""; }',
                'svg; !raw-svg "";', '!raw-svg ""; svg;', '!comment ""; !raw-svg "";',
                'svg fill=url(#x);', 'svg a=颜色;', 'svg a=;', 'svg a="', 'svg a="""oops;',
                r'svg a="\q";', "svg { // test\n }",
            ]],
        ]:
            with self.subTest(case=case), self.assertRaises(VelaError):
                compile_svg(case)


class StepTests(unittest.TestCase):
    def test_pending(self):
        parser = Parser(HEADER + '''svg xmlns:q="http://www.w3.org/1999/xlink" {
          use #dot fill="url(#grad)" data-note="url(#ignore)";
          use q:href=#dot;
          animate opacity begin="trigger.click;0.3s;intro.end+0.2s";
          style { """.a { mask: url( '#m' ); content:"url(#skip)" } /* url(#no) */"""; }
          g id=dot { mask id=m; }
          rect id=trigger; animate id=intro; linearGradient id=grad;
          image href="other.svg#external";
        }''')
        states = [(s.kind, s.name, sorted(parser.references.pending)) for s in parser.steps()]
        self.assertEqual(states[1], ("leaf", "use", ["dot", "grad"]))
        self.assertIn(("close", "style", ["dot", "grad", "intro", "m", "trigger"]), states)
        self.assertIn(("open", "g", ["grad", "intro", "m", "trigger"]), states)
        self.assertEqual(states[-1], ("document", "", []))

    def test_snapshot(self):
        prefix = HEADER + "svg { g { use #x;"
        self.assertEqual(serialize(parse(prefix, snapshot=True)), compile_svg(prefix + "}}"))
        with self.assertRaises(VelaError):
            parse(prefix)
        for tail in (' path "M1', ' circle 1 2 3', ' "abc"', ' @bad;', ' rect 10;'):
            with self.subTest(tail=tail), self.assertRaises(VelaError):
                parse(prefix + tail, snapshot=True)

    def test_only_complete_nodes_committed(self):
        parser = Parser(HEADER + 'svg { circle r=3; g id=invalid { path "broken')
        steps = parser.steps()
        self.assertEqual([next(steps).kind for _ in range(3)], ["open", "leaf", "open"])
        before = serialize(parser.document)
        with self.assertRaises(VelaError):
            next(steps)
        self.assertEqual(serialize(parser.document), before)


class CliTests(unittest.TestCase):
    def cli(self, text, *args):
        return subprocess.run([sys.executable, "-m", "vela", *args],
                              input=text.encode(), capture_output=True)

    def test_output_and_check(self):
        text = HEADER + "svg { circle r=5; }"
        self.assertEqual(self.cli(text).stdout, compile_svg(text))
        self.assertEqual(self.cli(text, "--check").stdout, b"")
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "valid.vela"
            path.write_text(text)
            out = path.with_suffix(".svg")
            self.assertEqual(self.cli("", str(path), "-o", str(out)).returncode, 0)
            self.assertEqual(out.read_bytes(), compile_svg(text))
            result = self.cli(HEADER + "svg {\r\n  circle 1 2 3 r=5; }", "-o", str(out))
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"<stdin>:3:16: error:", result.stderr)
            self.assertIn(b"^", result.stderr)
            self.assertEqual(out.read_bytes(), compile_svg(text))

    def test_unresolved(self):
        text = HEADER + "svg { use #missing; }"
        result = self.cli(text, "--steps")
        self.assertEqual(result.returncode, 0)
        self.assertIn(b"warning", result.stderr)
        self.assertEqual(json.loads(result.stdout.splitlines()[-1])["pending"], ["missing"])
        for source in [text, HEADER + "svg { g id=a; g id=a; }"]:
            result = self.cli(source, "--strict-refs")
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
