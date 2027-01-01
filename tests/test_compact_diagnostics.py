"""Long one-line programs and recursive errors should fit into a short report."""

import json
import unittest
from contextlib import redirect_stderr
from io import StringIO

from vela import VelaError, compile_svg
from vela.__main__ import report
from vela.common.sources import Sources


def displayed(exc, source, *, as_json=False):
    stream = StringIO()
    with redirect_stderr(stream):
        report(exc, source, "main.vela", as_json=as_json)
    return stream.getvalue()


class CompactDiagnosticsTests(unittest.TestCase):
    def test_long_line_retains_absolute_unicode_position_and_caret(self):
        line = 'svg! { text! {|' + '𠀀' * 500 + 'x' * 100 + '|} circle! 1 2 3 r=5; }'
        source = "vela! 0.5;\r\n" + line + "\r\n"
        with self.assertRaises(VelaError) as caught:
            compile_svg(source)
        diagnostic = json.loads(displayed(caught.exception, source, as_json=True))
        col = line.index("r=5") + 1
        self.assertEqual((diagnostic["line"], diagnostic["column"]), (2, col))
        self.assertEqual(diagnostic["offset"], source.index("r=5"))
        excerpt = diagnostic["snippet"]
        self.assertEqual(len(excerpt), 240)
        self.assertEqual(excerpt, line[diagnostic["snippet_column"] - 1:])
        title, snippet, caret, *_ = displayed(caught.exception, source).splitlines()
        self.assertIn(f"main.vela:2:{col}:", title)
        self.assertEqual(caret.index("^"), snippet.index("r=5"))

    def test_recursive_calls_show_gap_without_changing_exception(self):
        source = "vela! 0.5; macro m(n){if(n){m(n-1);}else{g! fill=$missing;}} svg!{m(24);}"
        with self.assertRaises(VelaError) as caught:
            compile_svg(source)
        exc = caught.exception
        d = exc.diagnostic(source)
        self.assertEqual(d["snippet"], source)
        self.assertNotIn("snippet_column", d)
        self.assertEqual(len(exc.stack), 25)
        self.assertEqual(len(d["calls"]), 12)
        self.assertEqual(d["calls_omitted"], {"after": 6, "count": 13})
        self.assertEqual(d["bindings"]["n"], 0)
        before, after = displayed(exc, source).split("13 calls omitted")
        self.assertEqual((before.count("→ m "), after.count("→ m ")), (6, 6))
        self.assertIn("→ g ", after)

    def test_module_chain_and_budget(self):
        sources = Sources("entry.vela", "entry")
        for i in range(15):
            sources.add(f"{i}.vela", "line", sources.files[-1].base)
        exc = VelaError(sources.files[-1].base, "too many steps", "E_BUDGET")
        exc.details["budget"] = {"metric": "steps", "used": 501, "limit": 500}
        exc.frame = 7
        exc.seed = 0
        d = sources.attach(exc).diagnostic()
        self.assertEqual((d["file"], d["offset"], d["frame"], d["seed"]), ("14.vela", 0, 7, 0))
        self.assertEqual(d["budget"], exc.details["budget"])
        self.assertEqual(d["imports_omitted"], {"after": 6, "count": 3})
        self.assertEqual((d["imports"][0]["file"], d["imports"][-1]["file"]), ("entry.vela", "13.vela"))

    def test_user_supplied_names_do_not_expand_error_output(self):
        name = "x" * 50000
        exc = VelaError(0, "Invalid " + name + " attribute")
        exc.origin = (name, 0)
        exc.stack = ((name, 0),)
        exc.details.update(attribute=name, bindings={name: 5, "i": 3})
        rendered = displayed(exc, name, as_json=True)
        self.assertLess(len(rendered), 2000)
        d = json.loads(rendered)
        self.assertTrue(d["message"].startswith("Invalid "))
        self.assertTrue(d["message"].endswith(" attribute"))
        self.assertEqual(d["bindings"], {"i": 3})
        self.assertEqual(d["bindings_omitted"], 1)
        self.assertIn(name, exc.details["bindings"])
