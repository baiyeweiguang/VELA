"""Shorthand uses ordinary JS reads without consuming the next SVG field."""

import unittest

from vela import VelaError, compile_svg, format_source

from .test_motion import BACKENDS


class InsertionTests(unittest.TestCase):
    def test_mixed_chains_and_field_boundaries(self):
        prefix = """!vela 0.2;
            const style2={panel:{fill:"gold",opacity:.7}}, p2={x:2,if:{值:3},seed:42};
            const rows=[[p2]], labels=["navy"];
            let i=0;
        """
        short = prefix + """
            !seed $p2.seed;
            svg {
              circle $rows[0][i++].x .5 $p2.if.值 ...style2.panel
                fill=$labels[i - 1] data-i=$i data-x=$p2["x"]/* comment */ data-y=$(Math.random());
              text 1 2 { !text $labels[0]; }
            }
        """
        long = prefix + """
            !seed 42;
            svg {
              circle $(rows[0][i++].x) .5 $(p2.if.值) ...(style2.panel)
                fill=$(labels[i - 1]) data-i=$i data-x=$(p2["x"]) data-y=$(Math.random());
              text 1 2 { !text $(labels[0]); }
            }
        """
        expected = compile_svg(long, backend="rust")
        self.assertIn(b'cx="2" cy=".5" r="3" fill="navy" opacity="0.7" data-i="1" data-x="2"', expected)
        for backend in BACKENDS:
            self.assertEqual(compile_svg(short, backend=backend), expected)
        for compact in (False, True):
            formatted = format_source(short, compact)
            self.assertIn("$p2.if.值 ...style2.panel", formatted)
            self.assertEqual(format_source(formatted, compact), formatted)
            for backend in BACKENDS:
                with self.subTest(backend=backend, compact=compact):
                    self.assertEqual(compile_svg(formatted, backend=backend), expected)

    def test_computed_keys_and_quoted_literals(self):
        src = """!vela 0.7;
            const items=[{stroke:"red"},{stroke:"blue"}];
            let i=0;
            svg ...items[i++] ...items[i++] data-i=$i data-key="$items[0].stroke" {
              g stroke=$items[Math.max(0,i-2)].stroke;
            }
        """
        for backend in BACKENDS:
            svg = compile_svg(src, backend=backend)
            self.assertIn(b'stroke="blue" data-i="2" data-key="$items[0].stroke"', svg)
            self.assertIn(b'<g stroke="red"/>', svg)

    def test_non_reads_still_require_parentheses(self):
        for value in ("$a.b()", "$a?.b", "$a.b+2", "$a.b++", "$a. x", "$a[0]px", "$a[]", "$(a).x"):
            with self.subTest(value=value), self.assertRaises(VelaError) as err:
                compile_svg("!vela 0.7;svg x=" + value + ";")
            self.assertEqual(err.exception.code, "E_PARSE")

    def test_diagnostics_point_to_the_mistake(self):
        for body, at, hint in (
            ('g fill="none">', ">", "Use {"),
            ("g fill=red>", ">", "Use {"),
            ("g fill=$p.color>", ">", "Use {"),
            ("g fill=url(#pond);", "url", '"url(#pond)"'),
            ('path $"M${x} 0";', '"', "$(`M${x} 0`)"),
            ('path "M"+x;', "+", "$("),
            ('path d="M"+x;', "+", "$("),
            ('path "M"+(x+1);', "+", "$("),
            ("if(x) continue;", "continue", "braces"),
            ("pulse(4.8s);", "s)", '"4.8s"'),
            ("pulse(320ms);", "ms)", '"320ms"'),
            ("g data=$x>1;", ">", "$(...)"),
            ("circle cx=2 +3;", "+", "precede named attributes"),
        ):
            src = "!vela 0.7;svg {" + body + "}"
            with self.subTest(body=body), self.assertRaises(VelaError) as err:
                compile_svg(src)
            diagnostic = err.exception.diagnostic(src)
            self.assertEqual(diagnostic["offset"], src.index(at, src.index("{")))
            self.assertIn(hint, diagnostic["message"])
            self.assertEqual(diagnostic["code"], "E_UNSUPPORTED" if body.startswith('path $"') else "E_PARSE")

    def test_svg_durations_and_macro_arguments_keep_their_spelling(self):
        src = """!vela 0.7;
            macro pulse(d){animate r from=3 to=6 dur=$d;}
            svg{circle 0 0 5{animate r from=1 to=2 dur=250ms; pulse(4.8); pulse("4.8s");}}
        """
        svg = compile_svg(src, strict_svg=True)
        for duration in (b'250ms', b'4.8', b'4.8s'):
            self.assertIn(b'dur="' + duration + b'"', svg)
