"""Fresh-process comparisons. Run python -m tests.bench_incremental."""

import argparse
import hashlib
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Each revision changes one occurrence in the original, untouched example.
CASES = {
    "2d": ("reflection", "#ffedb6", lambda i: f"#ffee{i:02x}"),
    "3d": ("orbit", ".25+Math.random()", lambda i: f".{25+i}+Math.random()"),
    "camera": ("orbit", "!intrinsic 875 875", lambda i: f"!intrinsic {875+i} 875"),
    "animation": ("pelican", 'glide(1500,"8s")', lambda i: f'glide(1500,"{8+i}s")'),
    "audio": ("audio/viaduct", "10.7*turn,1.24", lambda i: f"10.7*turn,{1.24+.01*i:.2f}"),
    "move": ("audio/viaduct", "10.7*turn", lambda i: f"{10.70+.01*i:.2f}*turn"),
    "lake": ("west-lake", "#ffdeb4", lambda i: f"#ffdc{i:02x}"),
}


def run(folder, entry, options, full=False):
    command = [sys.executable, "-m", "vela", "build", entry.name, "--stats", *options]
    if full:
        command.append("--no-cache")
    env = {**os.environ, "PYTHONPATH": os.pathsep.join(map(str, sys.path))}
    start = time.perf_counter_ns()
    proc = subprocess.run(command, cwd=folder, env=env, capture_output=True, text=True)
    ms = (time.perf_counter_ns() - start) / 1e6
    if proc.returncode:
        raise RuntimeError(proc.stderr)
    outputs = {}
    for ext in (".svg", ".wav"):
        path = folder / "build" / entry.with_suffix(ext).name
        if path.exists():
            outputs[ext] = hashlib.sha256(path.read_bytes()).hexdigest()
    return {"ms": ms, "sha256": outputs, "stats": json.loads(proc.stderr.splitlines()[-1])}


def measure(case, rounds, options):
    name, old, replacement = CASES[case]
    src = ROOT / "examples" / (name + ".vela")
    text = src.read_text(encoding="utf-8")
    if text.count(old) != 1:
        raise ValueError(f"ambiguous edit for {name}: {old}")
    with tempfile.TemporaryDirectory() as directory:
        folder = Path(directory)
        entry = folder / src.name
        entry.write_text(text, encoding="utf-8")
        first = run(folder, entry, options)
        previous = first["sha256"]
        rows = []
        for i in range(1, rounds + 1):
            new = replacement(i)
            entry.write_text(text.replace(old, new), encoding="utf-8")
            row = {"replacement": new}
            # Alternate ordering to reduce bias from OS file caches.
            for mode in (("incremental", "full") if i % 2 else ("full", "incremental")):
                row[mode] = run(folder, entry, options, full=mode == "full")
            current = row["incremental"]["sha256"]
            if current != row["full"]["sha256"] or current == previous:
                raise AssertionError((case, row))
            previous = current
            rows.append(row)
        med = {mode: statistics.median(row[mode]["ms"] for row in rows)
               for mode in ("incremental", "full")}
        cache = folder / "build" / entry.stem
        size = sum(p.stat().st_size for p in cache.rglob("*") if p.is_file())
        return dict(case=case, example=name, edit=old, first=first, revisions=rows, medians_ms=med,
                    speedup=med["full"]/med["incremental"], cache_bytes=size)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--rounds", type=int, default=3, choices=range(1, 21))
    p.add_argument("--only", nargs="+", choices=CASES)
    p.add_argument("--out", type=Path)
    p.add_argument("--3d-backend", choices=("python", "cpp", "auto"), default="auto", dest="backend3d")
    args = p.parse_args()
    options = ["--backend", "python", "--3d-backend", args.backend3d, "-O1",
               "--projection-digits", "2", "--seed", "123"]
    data = dict(platform=platform.platform(), python=platform.python_version(),
                options=options, rounds=args.rounds, cases=[])
    for case in args.only or CASES:
        item = measure(case, args.rounds, options)
        data["cases"].append(item)
        med = item["medians_ms"]
        print(f"{case:10} full {med['full']:8.1f} ms   incremental {med['incremental']:8.1f} ms"
              f"   {item['speedup']:.2f}x", flush=True)
        if args.out:
            args.out.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
