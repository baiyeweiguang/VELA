"""Compare complete unittest discovery logs without conflating failures and methods."""

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re


def read_log(path, *, verbose=True):
    text = path.read_text(encoding="utf-8")
    summary = re.search(r"^Ran (\d+) tests? in .*?\n\n(OK|FAILED)(.*)$", text, re.M)
    if not summary:
        raise ValueError(f"{path}: incomplete discovery log")
    count, result, fields = summary.groups()
    counts = {name: int(value) for name, value in re.findall(r"(\w+)=(\d+)", fields)}
    if set(counts) - {"failures", "errors", "skipped"}:
        raise ValueError(f"{path}: unexpected discovery status {fields}")
    methods = {}
    for match in re.finditer(r"^test_\w+ \((tests\.[\w.]+)\) \.\.\. (.*)$", text, re.M):
        name, status = match.groups()
        # unittest prints the method again if a failed subtest is
        # followed by a method-level exception. Count unique IDs below.
        methods[name] = status if status.startswith("skipped ") else "ok"
    failures = defaultdict(list)
    header = re.compile(r"^(FAIL|ERROR): test_\w+ \((tests\.[\w.]+)\)(.*)$")
    for number, line in enumerate(text.splitlines(), start=1):
        match = header.match(line)
        if match:
            kind, name, case = match.groups()
            failures[name].append({"kind": kind, "case": case.strip(), "line": number})
    tally = Counter(entry["kind"] for group in failures.values() for entry in group)
    if (tally["FAIL"], tally["ERROR"]) != (counts.get("failures", 0), counts.get("errors", 0)):
        raise ValueError(f"{path}: exception headers disagree with summary")
    if (result == "FAILED") != bool(failures):
        raise ValueError(f"{path}: inconsistent result")
    if verbose:
        if len(methods) != int(count) or not failures.keys() <= methods.keys():
            raise ValueError(f"{path}: expected {count} unique verbose method IDs, got {len(methods)}")
        if sum(s.startswith("skipped ") for s in methods.values()) != counts.get("skipped", 0):
            raise ValueError(f"{path}: incomplete skip list")
    if not verbose:
        return int(count), dict(failures)
    methods.update(failures)
    return int(count), methods


def compare(paths, historic=None):
    logs = {name: read_log(path)[1] for name, path in paths.items()}
    names = logs["baseline"].keys()
    if any(run.keys() != names for run in logs.values()):
        raise ValueError("Discovery method IDs changed across the three runs")
    if historic:
        size, previous = read_log(historic, verbose=False)
        if size != len(names) or not previous.keys() <= names:
            raise ValueError("Historical failures cannot be matched to this discovery suite")
        logs["historic"] = previous
    rows = {}
    for name in sorted(names):
        row = {key: run.get(name) for key, run in logs.items()}
        if isinstance(row["candidate"], list) and not isinstance(row["baseline"], list):
            category = "remaining failure"
        elif row["candidate"] != "ok" and not isinstance(row["candidate"], list) and row["baseline"] == "ok":
            category = "new skip"
        elif row["baseline"] != "ok":
            category = "baseline failure" if isinstance(row["baseline"], list) else "baseline skip"
        elif isinstance(row["unchanged"], list):
            category = "passed after input migration"
        elif row["unchanged"] != "ok":
            category = "previously skipped"
        elif row.get("historic"):
            category = "already passed with unchanged inputs"
        else:
            category = "passed"
        row["category"] = category
        rows[name] = row
    report = {"methods": dict(Counter(r["category"] for r in rows.values()))}
    if historic:
        report["historic_incidents_by_method_outcome"] = dict(Counter(
            row["category"] for row in rows.values() for _ in row["historic"] or []
        ))
    report["results"] = rows
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("baseline", "unchanged", "candidate"):
        parser.add_argument(key, type=Path, help="verbose unittest discovery log")
    parser.add_argument("--historic", type=Path, help="earlier log, failure headers only")
    args = parser.parse_args()
    logs = {k: getattr(args, k) for k in ("baseline", "unchanged", "candidate")}
    print(json.dumps(compare(logs, args.historic), indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
