"""Time complete compile_media calls in fresh processes, alternating checkout order.

python tests/bench_numeric.py --before ../base --after . --runs 3 --json timings.json

Use the same Python for both checkouts. For different C++ builds, put each build's
_vela_native*.so in its checkout root (searched before PYTHONPATH and site-packages).
"""

import argparse
import gc
import json
import os
import platform
import subprocess
import sys
from pathlib import Path
from statistics import median
from time import perf_counter, process_time

CASES = (
    "curve", "reflection", "pelican",
    "visibility", "orbit", "summit",
    "dial", "astrolabe", "viaduct", "crane-lantern",
    "audio/beats", "audio/viaduct",
)


def worker(options):
    sys.path.insert(0, str(Path.cwd()))
    from vela import compile_media

    source = sys.stdin.buffer.read().decode()
    # Warm up the VM and platform detection without compiling the measured source.
    compile_media("!vela 0.4; svg {}", **options)
    gc.collect()
    wall, cpu = perf_counter(), process_time()
    media = compile_media(source, **options)
    cpu, wall = process_time() - cpu, perf_counter() - wall
    m = media.manifest
    checks = {k: m[k] for k in (
        "source_sha256", "output_sha256", "budget_used", "active_seed",
        "random_calls", "random_position",
    )}
    checks["pcm_sha256"] = m["audio"]["pcm_sha256"]
    print(json.dumps({
        "cpu_ms": cpu * 1000, "wall_ms": wall * 1000, "checks": checks,
        "numeric": m.get("numeric"),
        "native": {k: v.__file__ for k, v in sys.modules.items() if k.startswith("_vela_native")},
    }))


def benchmark(roots, source, options, runs):
    command = [sys.executable, Path(__file__).resolve(), "--worker", json.dumps(options)]
    env = {**os.environ, "PYTHONHASHSEED": "0"}
    samples = {label: [] for label in roots}
    expected = None
    for i in range(runs):
        for label in (reversed(roots) if i % 2 else roots):
            raw = subprocess.check_output(command, input=source, cwd=roots[label], env=env)
            sample = json.loads(raw)
            checks = sample.pop("checks")
            if expected is None:
                expected = checks
            for key, value in checks.items():
                if value != expected[key]:
                    raise SystemExit(f"{label} run {i+1}: {key} differs: {expected[key]} vs {value}")
            samples[label].append(sample)
    medians = {
        label: {k: median(s[k] for s in rows) for k in ("cpu_ms", "wall_ms")}
        for label, rows in samples.items()
    }
    return {"options": options, "checks": expected, "medians": medians, "samples": samples}


def main():
    if __package__:
        from .examples import EXAMPLE_OPTIONS, EXAMPLES
    else:
        from examples import EXAMPLE_OPTIONS, EXAMPLES

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", required=True, type=Path)
    parser.add_argument("--after", type=Path)
    parser.add_argument("--backend", choices=("cpp", "python"), default="cpp")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--json", type=Path)
    parser.add_argument("sources", nargs="*", type=Path)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    roots = {"before": args.before.resolve()}
    if args.after:
        roots["after"] = args.after.resolve()
    for root in roots.values():
        if not (root / "vela" / "__init__.py").is_file():
            parser.error(f"No VELA checkout in {root}")
    cases = {}
    labels = "  ".join(f"{k:>17}" for k in roots)
    print("Median CPU / wall (ms)".ljust(34), labels, " CPU speedup" if args.after else "")
    for path in args.sources or [EXAMPLES / f"{name}.vela" for name in CASES]:
        name = str(path.relative_to(EXAMPLES)) if path.is_relative_to(EXAMPLES) else str(path)
        print(f"{name:<34}", end=" ", flush=True)
        options = dict(seed=42, backend=args.backend, backend3d=args.backend,
                       projection_digits=6, optimization=1)
        options.update(EXAMPLE_OPTIONS.get(path.stem, {}))
        result = benchmark(roots, path.read_bytes(), options, args.runs)
        cases[name] = result
        med = result["medians"]
        for row in med.values():
            print(f"{row['cpu_ms']:8.2f}/{row['wall_ms']:8.2f}", end="  ")
        print(f"{med['before']['cpu_ms'] / med['after']['cpu_ms']:6.3f}x" if args.after else "")
    if args.json:
        report = {"python": sys.version, "platform": platform.platform(),
                  "roots": {k: str(v) for k, v in roots.items()}, "cases": cases}
        args.json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--worker"]:
        worker(json.loads(sys.argv[2]))
    else:
        main()
