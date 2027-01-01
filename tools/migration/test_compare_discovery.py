"""Regression checks for the full-suite migration ledger."""

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from compare_discovery import compare, read_log


CASE = "tests.test_example.Example.test_one"
OK = f"test_one ({CASE}) ... ok\n\nRan 1 test in 0.1s\n\nOK\n"
FAILED = f"""test_one ({CASE}) ...
  test_one ({CASE}) (x=1) ... FAIL
test_one ({CASE}) ... ERROR
======================================================================
FAIL: test_one ({CASE}) (x=1)
----------------------------------------------------------------------
AssertionError
======================================================================
ERROR: test_one ({CASE})
----------------------------------------------------------------------
ValueError
----------------------------------------------------------------------
Ran 1 test in 0.1s

FAILED (failures=1, errors=1)
"""


class DiscoveryTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.logs = {k: Path(folder.name, k) for k in ("baseline", "unchanged", "candidate")}
        for key, path in self.logs.items():
            path.write_text(FAILED if key == "unchanged" else OK, encoding="utf-8")

    def test_subtests_are_not_counted_as_distinct_methods(self):
        report = compare(self.logs)
        self.assertEqual(report["methods"], {"passed after input migration": 1})
        entries = report["results"][CASE]["unchanged"]
        self.assertEqual([e["kind"] for e in entries], ["FAIL", "ERROR"])
        self.assertEqual(entries[0]["case"], "(x=1)")

    def test_new_skip_is_not_a_pass(self):
        skipped = OK.replace("... ok", "... skipped 'missing tool'").replace("OK", "OK (skipped=1)")
        self.logs["candidate"].write_text(skipped, encoding="utf-8")
        self.assertEqual(compare(self.logs)["methods"], {"new skip": 1})

    def test_incomplete_or_different_runs_are_rejected(self):
        for invalid in (OK.split("Ran")[0], FAILED.replace("errors=1", "errors=2"),
                        OK.replace("Example", "Different")):
            self.logs["candidate"].write_text(invalid, encoding="utf-8")
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                compare(self.logs)

    def test_non_verbose_historical_failures(self):
        path = self.logs["unchanged"]
        path.write_text(FAILED[FAILED.index("===="):], encoding="utf-8")
        count, failures = read_log(path, verbose=False)
        self.assertEqual((count, len(failures[CASE])), (1, 2))
        with self.assertRaises(ValueError):
            read_log(path)
