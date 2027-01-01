import unittest

from vela import Limits, VelaError, compile_svg, format_source


class DeepNestingTests(unittest.TestCase):
    def test_mixed_blocks_keep_scope_and_event_order(self):
        depth = 500
        source = (
            "vela! 0.3; svg! { const x=1;"
            + "g! { if (true) { {" * depth
            + "const [x]=[2]; circle! r=$x;"
            + "}}}" * depth
            + "circle! r=$x; }"
        )
        events = []

        def record(event, document):
            events.append((event["kind"], event["name"]))

        output = compile_svg(format_source(source, compact=True), on_step=record)
        self.assertIn(b'<circle r="2"/>' + b"</g>" * depth + b'<circle r="1"/>', output)
        self.assertEqual(
            events,
            [("syntax", ""), ("computed", "const"), ("computed", "const"), ("node", "circle")]
            + [("computed", "block"), ("computed", "if"), ("node", "g")] * depth
            + [("node", "circle"), ("node", "svg"), ("document", "")],
        )

    def test_break_commits_partial_iteration(self):
        depth = 1500
        source = (
            "vela! 0.3; svg! { for (const x of [1,2]) {"
            + "g! {" * depth
            + "circle! r=$x; break;"
            + "}" * depth
            + "rect!; } line!; }"
        )
        self.assertTrue(
            compile_svg(source).endswith(b'<circle r="1"/>' + b"</g>" * depth + b"<line/></svg>")
        )

    def test_syntax_and_budget_diagnostics(self):
        depth = 1500
        source = "vela! 0.3; svg! {" + "g! {" * depth + "circle!;" + "}" * (depth + 1)
        with self.assertRaises(VelaError) as missing:
            compile_svg(source[:-1])
        self.assertEqual(
            (missing.exception.code, missing.exception.offset), ("E_PARSE", len(source) - 1)
        )

        with self.assertRaises(VelaError) as budget:
            compile_svg(source, limits=Limits(nodes=depth + 1))
        at = source.index("circle")
        self.assertEqual((budget.exception.code, budget.exception.offset), ("E_BUDGET", at))
        self.assertEqual(budget.exception.origin, ("circle", at))
