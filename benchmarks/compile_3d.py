"""Compare the Python and Release C++ backends on the same fixed VELA programs.

Run python benchmarks/compile_3d.py --out report.json from a checkout with
the native extension installed. No extra benchmark dependencies are required.
"""

from __future__ import annotations

import argparse
import gc
import hashlib
import json
import platform
import subprocess
import sys
from contextlib import ExitStack, contextmanager
from pathlib import Path
from statistics import median
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
BACKENDS = ("python", "cpp")
STAGES = ("collect", "pack", "kernel", "unpack", "assemble")
CHECKS = (
    "source_sha256",
    "seed",
    "projection_digits",
    "limits",
    "step_version",
    "steps",
    "random_calls",
    "output_sha256",
    "output_bytes",
)
SEED = 42
DIGITS = 6


def cases():
    def example(name):
        return (ROOT / "examples" / f"{name}.vela").read_bytes().decode()

    def replace(text, old, new):
        if text.count(old) != 1:
            raise ValueError(f"Fixture changed: expected one occurrence of {old!r}")
        return text.replace(old, new)

    torus = example("visibility")
    dense = replace(torus, "N=36, M=16", "N=72, M=32")
    moving = replace(torus, "mesh $V", "!orbit 360 dur=8s samples=24; mesh $V")
    solid = replace(moving, "mode=hidden", "mode=solid fill=#82c3b0")
    # Source, mesh vertices, mesh faces, actual camera samples.
    return {
        "branches": (example("branches"), 0, 0, 0),
        "orbit-small": (example("orbit"), 12, 20, 120),
        "torus-hidden-static": (torus, 576, 576, 1),
        "torus-hidden-dense": (dense, 2304, 2304, 1),
        "torus-hidden-orbit": (moving, 576, 576, 24),
        "torus-solid-orbit": (solid, 576, 576, 24),
    }


def command(*args):
    try:
        return subprocess.check_output(args, cwd=ROOT, text=True, stderr=subprocess.DEVNULL).strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def environment():
    model = platform.processor()
    if sys.platform == "linux" and Path("/proc/cpuinfo").is_file():
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                model = line.partition(":")[2].strip()
                break
    elif sys.platform == "darwin":
        model = command("sysctl", "-n", "machdep.cpu.brand_string") or model
    changes = command("git", "status", "--porcelain")
    return {
        "commit": command("git", "rev-parse", "HEAD"),
        "dirty": None if changes is None else bool(changes),
        "script_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "cpu": model,
        "machine": platform.machine(),
        "system": platform.platform(),
        "python": sys.version,
    }


def peak_rss():
    """OS high-water mark after the first compile, before manifest construction."""
    try:
        if sys.platform == "linux":
            for line in Path("/proc/self/status").read_text().splitlines():
                if line.startswith("VmHWM:"):
                    return int(line.split()[1]) * 1024, "VmHWM"
        elif sys.platform == "darwin":
            import resource

            return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss, "ru_maxrss"
        elif sys.platform == "win32":
            import ctypes as ct
            from ctypes.wintypes import DWORD, HANDLE

            class Counters(ct.Structure):
                _fields_ = [
                    ("cb", DWORD),
                    ("faults", DWORD),
                    ("peak_working_set", ct.c_size_t),
                    ("remaining_fields", ct.c_size_t * 7),
                ]

            current = ct.windll.kernel32.GetCurrentProcess
            current.restype = HANDLE
            query = ct.windll.psapi.GetProcessMemoryInfo
            query.argtypes = [HANDLE, ct.POINTER(Counters), DWORD]
            stats = Counters()
            stats.cb = ct.sizeof(stats)
            if query(current(), ct.byref(stats), stats.cb):
                return stats.peak_working_set, "PeakWorkingSetSize"
    except (OSError, AttributeError, ImportError):
        pass
    return None, None


def worker(name, requested):
    # Each worker imports the compiler separately. Do not preload the extension.
    sys.path.insert(0, str(ROOT))
    start = perf_counter()
    from vela import Compiler

    import_s = perf_counter() - start
    source, _, _, samples = cases()[name]
    expected = requested if samples else None
    baseline = None
    for _ in sys.stdin:
        gc.collect()
        start = perf_counter()
        vm = Compiler(
            source,
            seed=SEED,
            projection_digits=DIGITS,
            strict_refs=True,
            backend3d=requested,
            profile3d=True,
        )
        svg = vm.compile()
        total = perf_counter() - start

        if baseline is None:
            peak, method = peak_rss()
        info = vm.manifest(svg)
        backend = info["backend3d"]
        if backend["used"] != expected or backend["requested"] != requested:
            raise RuntimeError(f"Unexpected backend for {name}: {backend}")
        if expected != "cpp" and "_vela_native3d" in sys.modules:
            raise RuntimeError("Non-native compilation loaded the extension")
        build = backend.get("build_info")
        if expected == "cpp" and build["build_type"].lower() != "release":
            raise RuntimeError("A Release build is required")
        stages = {k: backend["timings"][k] if samples else 0.0 for k in STAGES}
        if samples and stages["kernel"] <= 0:
            raise RuntimeError("Missing 3D kernel measurement")
        times = {"total": total, "stage_3d": sum(stages.values()), **stages}
        checks = {key: info[key] for key in CHECKS}
        checks.update(allocated=vm.allocated, paths=svg.count(b"<path "))
        if baseline is None:
            baseline = checks
            initial = {
                "used": expected,
                "build_info": build,
                "counters": backend.get("counters"),
                "peak_rss_bytes": peak,
                "peak_rss_method": method,
                "import_vela_s": import_s,
                "first_compile_s": total,
                **checks,
            }
            if expected == "cpp":
                binary = Path(sys.modules["_vela_native3d"].__file__)
                initial["extension_sha256"] = hashlib.sha256(binary.read_bytes()).hexdigest()
            print(json.dumps(initial), flush=True)
        else:
            if checks != baseline:
                raise RuntimeError(f"Non-deterministic result for {name} on {requested}")
            print(json.dumps(times), flush=True)
        del vm, svg, info, backend


@contextmanager
def process(name, backend):
    # Warm up once. Leave this worker idle when its counterpart is running.
    start = perf_counter()
    args = [sys.executable, str(Path(__file__).resolve()), "--worker", name, backend]
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:

        def measure():
            print("run", file=proc.stdin, flush=True)
            reply = proc.stdout.readline()
            if not reply:
                raise RuntimeError(f"{name} / {backend} benchmark subprocess failed")
            return json.loads(reply)

        try:
            initial = measure()
            initial["launch_to_first_result_s"] = perf_counter() - start
            yield initial, measure
        finally:
            proc.stdin.close()
        if proc.wait():
            raise RuntimeError(f"{name} / {backend} subprocess exited abnormally")


def summarize(runs):
    stats = {}
    for key in runs[0]:
        values = [r[key] for r in runs]
        mid = median(values)
        stats[key] = {
            "median": mid,
            "mad": median(abs(t - mid) for t in values),
            "samples": values,
        }
    return stats


def benchmark(name, repeats):
    src, vertices, faces, samples = cases()[name]
    case = {
        "source_bytes": len(src.encode()),
        "vertices": vertices,
        "faces": faces,
        "samples": samples,
    }
    runs = {b: [] for b in BACKENDS}
    with ExitStack() as stack:
        get = {}
        for b in BACKENDS:
            case[b], get[b] = stack.enter_context(process(name, b))
        for i in range(repeats):
            for b in BACKENDS if i % 2 == 0 else reversed(BACKENDS):
                runs[b].append(get[b]())
    for b in BACKENDS:
        case[b]["seconds"] = summarize(runs[b])
    ref, native = case["python"], case["cpp"]
    case["mismatches"] = [k for k in (*CHECKS, "allocated", "paths") if ref[k] != native[k]]
    # Small 2D timings check overhead. Ratios on them are dominated by noise.
    if samples and not case["mismatches"]:
        case["speedup"] = {
            k: ref["seconds"][k]["median"] / native["seconds"][k]["median"]
            for k in ("kernel", "stage_3d", "total")
        }
    return case


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--out", type=Path, default=Path("compile-3d.json"))
    cli.add_argument("--case", choices=list(cases()), action="append")
    cli.add_argument("--repeats", type=int, default=5)
    cli.add_argument("--worker", nargs=2, help=argparse.SUPPRESS)
    args = cli.parse_args()
    if args.worker:
        worker(*args.worker)
        return 0
    if args.repeats < 5:
        cli.error("use at least five timed compiles after warm-up")
    report = {
        "environment": environment(),
        "method": {
            "warmup": 1,
            "repeats": args.repeats,
            "order": "alternating",
            "peak": "fresh worker through first compilation, including interpreter",
            "stage_3d": "sum of collect, pack, kernel, unpack, assemble",
            "mad": "median absolute deviation in seconds",
        },
        "cases": {},
    }
    args.out.parent.mkdir(exist_ok=True, parents=True)
    for name in dict.fromkeys(args.case or cases()):
        case = report["cases"][name] = benchmark(name, args.repeats)
        args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        times = [case[b]["seconds"]["total"]["median"] * 1000 for b in BACKENDS]
        summary = f"{name}: Python {times[0]:.3f} ms, C++ {times[1]:.3f} ms"
        if case["mismatches"]:
            summary += " FAILED: " + ", ".join(case["mismatches"])
        elif "speedup" in case:
            summary += " | " + ", ".join(f"{k} {v:.2f}x" for k, v in case["speedup"].items())
        else:
            summary += " (2D control, no extension loaded)"
        print(summary, flush=True)
    return int(any(c["mismatches"] for c in report["cases"].values()))


if __name__ == "__main__":
    raise SystemExit(main())
