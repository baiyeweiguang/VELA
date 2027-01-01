"""T09. Replay a trusted, extracted audit suite without changing the original."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

from migrate import convert, parse


def reviewed(file, key, ports):
    patch = ports.get(str(key))
    if not patch or hashlib.sha256(file.read_bytes()).hexdigest() != patch["sha256"]:
        return False
    if "lines" in patch:
        lines = file.read_text().splitlines(keepends=True)
        for i, line in patch["lines"].items():
            lines[int(i)] = line+"\n"
        file.write_text("".join(lines))
    else:
        file.write_text(patch["source"])
    return True


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("suite", type=Path, help="old implementation directory containing cases and runner.py")
    ap.add_argument("destination", type=Path, help="new private directory")
    ap.add_argument("cli", type=Path)
    ap.add_argument("target", type=Path, help="Cargo target directory for probe.py")
    ap.add_argument("--legacy", type=Path, help="migrate cases with this frozen CLI first")
    ap.add_argument("--adapt-order", action="store_true",
                    help="replace the second explicit write in order/order_bad with a spread")
    ap.add_argument("--overrides", type=Path, help="reviewed candidate cases, laid out like cases/")
    ap.add_argument("--fixtures", type=Path, default=Path("benchmarks/m1/fixtures"))
    args = ap.parse_args()
    if not args.fixtures.is_dir():
        ap.error("T09 requires local M1 fixtures. Supply their directory with --fixtures.")
    root = args.destination.resolve()
    root.mkdir()
    suite = root/"implementation"
    suite.mkdir()
    for name in ("runner.py", "probe.py", "probe.rs", "more.py", "accept.py", "summary.py"):
        shutil.copy(args.suite/name, suite)
    fixtures = root/"baseline/benchmarks/m1/fixtures"
    shutil.copytree(args.fixtures, fixtures)
    shutil.copytree(args.suite/"cases", suite/"cases")
    issues = {}
    if args.legacy:
        ports = json.loads(Path(__file__).with_name("audit.json").read_text())
        if not args.adapt_order:
            for label in ("order", "order_bad"):
                ports.pop(label+"/main.vela")
        # The historical extra runner embeds six complete old sources in Python.
        # Require a reviewed port, preserving its assertions and output names.
        if args.overrides and (args.overrides/"more.py").is_file():
            shutil.copy(args.overrides/"more.py", suite)
        elif not reviewed(suite/"more.py", "more.py", ports):
            issues["more.py"] = "supply a reviewed candidate extra runner under --overrides"
        for file in sorted((suite/"cases").glob("*/*.vela")):
            rel = file.relative_to(suite/"cases")
            if args.overrides and (args.overrides/rel).is_file():
                shutil.copy(args.overrides/rel, file)
                continue
            if reviewed(file, rel, ports):
                continue
            source = file.read_bytes().decode()
            try:
                result = convert(source, parse(args.legacy.resolve(), source))
            except ValueError as e:
                issues[str(rel)] = str(e)
                continue
            if result["issues"]:
                issues[str(rel)] = result["issues"]
            else:
                file.write_bytes(result["source"].encode())
        (root/"blocked.json").write_text(json.dumps(issues, ensure_ascii=False, indent=2))
        if issues:
            sys.exit(f"{len(issues)} files require review. See {root/'blocked.json'}")
    name = "candidate" if args.legacy else "frozen"
    failed = []
    for script, tail in [("runner", [args.cli.resolve()]), ("probe", [args.target.resolve()]),
                         ("more", [args.cli.resolve()]), ("accept", []), ("summary", [])]:
        with (root/(script+".log")).open("w") as log:
            proc = subprocess.run([sys.executable, script+".py", name, *tail], cwd=suite,
                                  stdout=log, stderr=subprocess.STDOUT)
        if proc.returncode:
            failed.append(script)
    rows = {p.parent.name: json.loads(p.read_text())
            for p in (suite/"results"/name).glob("*/cmd.json")}
    pairs = [label for label, row in rows.items() if "whole" in row and "linked" in row]
    mismatches = [label for label in pairs if rows[label]["whole"] != rows[label]["linked"]]
    expected = set(json.loads(Path(__file__).with_name("pairs.json").read_text()))
    added = set(pairs) - expected
    missing = expected - set(pairs)
    summary = dict(missing=sorted(missing), added=sorted(added), cases=len(rows), pairs=len(pairs), mismatches=mismatches, failed=failed,
                   whole_only={k: v.get("link", {}).get("code") for k, v in rows.items()
                               if "whole" in v and "linked" not in v})
    print(json.dumps(summary, indent=2))
    if (failed or len(rows) != 141 or len(expected) != 96 or missing or mismatches or
            "checks 44 failures 0" not in (root/"accept.log").read_text()):
        sys.exit(1)


if __name__ == "__main__":
    main()
