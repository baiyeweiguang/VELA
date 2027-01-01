"""Measure complete sources. Requires tiktoken with o200k_base available."""
import importlib.metadata
from collections import Counter
from pathlib import Path
import subprocess
import json
import sys
import tiktoken
from migrate import convert, parse

BASE = "b7ac59a7543557dfcdf505a2fa58bf124bb3e0ab"
encoding = tiktoken.get_encoding("o200k_base")


def count(text):
    return len(encoding.encode_ordinary(text))


def previous(path):
    return subprocess.check_output(["git", "show", f"{BASE}:{path}"]).decode()


def measure(paths):
    totals = dict(files=0, before=0, after=0, pending=[])
    for path in paths:
        old, new = previous(path), path.read_bytes().decode()
        if old.startswith("!vela") and not new.startswith("vela!"):
            totals["pending"].append(str(path))
        totals["files"] += 1
        totals["before"] += count(old)
        totals["after"] += count(new)
    return totals


def syntax_only(cli, paths):
    # Isolate the spelling change on the old corpus. Exclude rejected 3D
    # directives, PCM rewrites, added emits, declarations and all formatting.
    totals = Counter()
    for path in paths:
        old = previous(path)
        report = convert(old, parse(cli, old))
        text = old
        for edit in sorted(report["edits"], key=lambda e: -e["offset"]):
            i, token, new = edit["offset"], edit["old"], edit["new"]
            if token and new == token+"!":
                totals["tags"] += 1
                text = text[:i]+new+text[i+len(token):]
            elif token.startswith("!") and new == token[1:]+"!":
                totals["directives"] += 1
                text = text[:i]+new+text[i+len(token):]
        totals["delta"] += count(text)-count(old)
        totals["bare_calls"] += len(report["calls"])
        totals["implicit_children"] += sum(c["collected"] for c in report["calls"])
    return totals


if __name__ == "__main__":
    result = {"tiktoken": importlib.metadata.version("tiktoken"), "encoding": encoding.name}
    if len(sys.argv) == 2:
        result["syntax_only"] = syntax_only(Path(sys.argv[1]).resolve(),
                                             sorted(Path("examples").rglob("*.vela")))
    for label, paths in [("examples", sorted(Path("examples").rglob("*.vela"))),
                         ("guide", [Path("docs/model-guide.md")]),
                         ("skill", sorted(Path("skills/vela").rglob("*.md")))]:
        result[label] = measure(paths)
    print(json.dumps(result, indent=2))
