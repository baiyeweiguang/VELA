"""Shorthand uses ordinary JS reads without consuming the next SVG field."""

import unittest

from vela import VelaError, compile_media, compile_svg, format_source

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
            svg{circle 0 0 5{animate r from=1 to=2 dur=250ms; pulse(4.8s); pulse(320ms); pulse("4.8s");}}
        """
        svg = compile_svg(src, strict_svg=True)
        for duration in (b'250ms', b'4.8', b'0.32', b'4.8s'):
            self.assertIn(b'dur="' + duration + b'"', svg)

    def test_time_literals_are_seconds_in_expressions(self):
        src = """!vela 0.7;
            const beat = 2ms, marks = [0s, beat, 2*beat];
            svg data-delay=$(1s+250ms) data-start=$(-.5s) data-rate=$(1e3ms) {
              !timeline $marks { circle 0 0 2 { animate r values=$([2,3,2]); } }
              !sound $marks $(t=>.1);
            }
        """
        ref = compile_media(src.replace("2ms", ".002").replace("0s", "0")
                            .replace("1s+250ms", "1.25").replace("-.5s", "-.5")
                            .replace("1e3ms", "1"), strict_svg=True)
        self.assertEqual(ref.audio.frames, 192)
        for text in (src, format_source(src), format_source(src, True)):
            actual = compile_media(text, strict_svg=True)
            self.assertEqual(actual.svg, ref.svg)
            self.assertEqual(actual.audio, ref.audio)
        for bad in ("1 ms", "2msx", "4s2", "1e309ms", "0x10s"):
            with self.subTest(bad=bad), self.assertRaises(VelaError):
                compile_svg(f"!vela 0.7; const t={bad}; svg;")

    def test_single_statements_and_nearest_else(self):
        src = """!vela 0.7;
            function sign(x){if(x<0) return -1; else if(x>0) return 1; else return 0;}
            let i=0;
            do i++; while(i<2);
            while(i<3) i++;
            svg data-i=$i {
              for(let j=0;j<5;j++){
                if(j===1) continue;
                if(j===3) break;
                circle $j 0 1;
              }
              for(const x of [-1,0,1])
                if(x>=0) if(x===0) rect 0 0 1 1; else circle $(sign(x)) 0 2;
            }
        """
        expected = compile_svg('!vela 0.7;svg data-i=3{circle 0 0 1;circle 2 0 1;rect 0 0 1 1;circle 1 0 2;}')
        for text in (src, format_source(src), format_source(src, True)):
            self.assertEqual(compile_svg(text), expected)

    def test_single_statement_restrictions(self):
        for body in ("if(true) let a=1;", "while(false) const a=1;",
                     "for(;;) function f(){}", "do macro m(){} while(false);"):
            with self.subTest(body=body), self.assertRaises(VelaError) as err:
                compile_svg("!vela 0.7;svg{" + body + "}")
            self.assertEqual(err.exception.code, "E_PARSE")
        for jump in ("continue", "break", "return"):
            with self.subTest(jump=jump), self.assertRaises(VelaError) as err:
                compile_svg(f"!vela 0.7;svg{{if(false) {jump};}}")
            self.assertEqual(err.exception.code, "E_CONTROL_FLOW")
