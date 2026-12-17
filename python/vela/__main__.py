"""Use the standalone Rust command dispatcher, including in notebooks."""

import json
import sys
import unicodedata

from . import _core


def report(exc, text, filename, level="error", as_json=False):
    d = exc.diagnostic(text, filename)
    if as_json:
        print(json.dumps({**d, "level": level}, ensure_ascii=False), file=sys.stderr)
        return
    col = d["column"] - d.get("snippet_column", 1)
    start = max(0, col - 60)
    snippet = d["snippet"][start : col + 80].expandtabs(4)
    prefix = d["snippet"][start:col].expandtabs(4)
    width = sum(
        2 if unicodedata.east_asian_width(c) in "WF" else 1
        for c in prefix
        if not unicodedata.combining(c)
    )
    print(
        f"{d['file']}:{d['line']}:{d['column']}: {level}: {exc.code} {d['message']}\n  {snippet}\n  {' ' * width}^",
        file=sys.stderr,
    )

    def frames(key):
        gap = d.get(key + "_omitted")
        for i, item in enumerate(d.get(key, [])):
            if gap and i == gap["after"]:
                print(f"  … {gap['count']} {key} omitted", file=sys.stderr)
            yield item
        if key == "calls" and d["node"]:
            yield d["node"]

    for item in frames("imports"):
        print(f"  import {item['file']}:{item['line']}:{item['column']}", file=sys.stderr)
    for item in frames("calls"):
        print(f"  → {item['name']} ({item.get('file', filename)}:{item['line']}:{item['column']})",
              file=sys.stderr)
    if d.get("javascript_stack"):
        for line in d["javascript_stack"].splitlines():
            if line.lstrip().startswith("at "):
                print(f"  {line.strip()}", file=sys.stderr)
                break
    if "frame" in d and "keyframe" not in d:
        print(f"  3D sample frame {d['frame']}", file=sys.stderr)
    if "global_frame" in d:
        print(f"  Track {d['track']}, audio event {d['event_index']}, "
              f"local sample {d['sample_index']}, global frame {d['global_frame']}",
              file=sys.stderr)
    if d.get("bindings"):
        print("  " + "  ".join(f"{k}={v}" for k, v in d["bindings"].items()), file=sys.stderr)
    if "seed" in d:
        print(f"  Replay the random sequence with --seed {d['seed']}", file=sys.stderr)


def _write(result):
    status, output, errors = result
    for stream, value in ((sys.stdout, output), (sys.stderr, errors)):
        if hasattr(stream, "buffer"):
            stream.buffer.write(value)
        else:
            stream.write(value.decode())
    return status


def arguments(argv):
    result = _core.arguments(list(argv))
    if result is not None:
        raise SystemExit(_write(result))


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    if argv is None and sys.stdout is sys.__stdout__ and sys.stderr is sys.__stderr__:
        return _core.main(args)
    arguments(args)
    data = b""
    if _core.needs_stdin(args):
        data = getattr(sys.stdin, "buffer", sys.stdin).read()
        if isinstance(data, str):
            data = data.encode()
    return _write(_core.cli(args, data))


if __name__ == "__main__":
    sys.exit(main())
