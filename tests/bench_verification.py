"""Run on a release CLI. Print measurements and check the intended proof reuse."""

import argparse
import json
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1]


def ring(cli, folder, k):
    result = subprocess.run(
        [cli, "check", "ring.vela", "--param", f"K={k}", "--json-errors", "--manifest", "report.json"],
        cwd=folder, capture_output=True, text=True,
    )
    if k == 64:
        error = json.loads(result.stderr)
        assert result.returncode and error["code"] == "E_VERIFY"
        claim = error["verification"]
        assert claim["status"] == "counterexample"
    else:
        result.check_returncode()
        claims = json.loads((folder / "report.json").read_text(encoding="utf-8"))["verification"]["claims"]
        claim = next(c for c in claims if "max_observed_radial_error_px_approx" in c)
        assert claim["status"] == "proved"
    return {"segments": k, "result": claim["status"], "deviation_px": claim["max_observed_radial_error_px_approx"]}


def run(cli, folder, *args):
    start = time.perf_counter()
    subprocess.run([cli, "build", "projection.vela", "--manifest", "report.json", *args], cwd=folder, check=True)
    seconds = time.perf_counter() - start
    svg = folder / "build/projection.svg"
    animation = ElementTree.parse(svg).find(".//{*}animate")
    info = {"svg_bytes": svg.stat().st_size, "knots": len(animation.attrib["values"].split(";"))}
    report = json.loads((folder / "report.json").read_text(encoding="utf-8"))
    v = report["verification"]
    if not v["claims"]:
        return seconds, info
    assert all(c["status"] == "proved" for c in v["claims"])
    motion = next(c for c in v["claims"] if "trajectory_bounds" in c)
    audio = next(c for c in v["claims"] if "wav.frames" in c["claim"])
    opt = v["optimization"] or {}
    return seconds, {
        **info,
        "trajectory_bound_px": motion["trajectory_bounds"][0]["bound_px_approx"],
        "optimization_delta_px": opt.get("maximum_error_px_approx"),
        "cached_motion": motion["cached"],
        "cached_optimization": opt.get("cached"),
        "cached_audio": audio["cached"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=ROOT / "target/release/vela")
    parser.add_argument("--runs", type=int, default=3)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    cli = args.cli.resolve()
    times, summaries = {}, {}
    cases = {
        "original": ["-O0", "--no-cache"],
        "optimized": ["-O2", "--no-cache"],
        "cold": ["-O2"],
        "tone": ["-O2", "--param", "tone=.35"],
        "camera": ["-O2", "--param", "tone=.35", "--param", "f=300"],
    }
    for i in range(args.runs):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "verification"
            shutil.copytree(ROOT / "examples/verification", folder, ignore=shutil.ignore_patterns("build", "release"))
            if i == 0:
                checks = [ring(cli, folder, k) for k in (64, 71, 79)]
            for name, options in cases.items():
                elapsed, entry = run(cli, folder, *options)
                if name == "original":
                    reference = [(folder / f"build/projection.{ext}").read_bytes() for ext in ("svg", "wav")]
                assert summaries.setdefault(name, entry) == entry, name
                times.setdefault(name, []).append(elapsed)
            # Same annotations and inputs, removing only the final check blocks.
            for file in ("projection.vela", "lib/lens.vela", "lib/timbre.vela"):
                path = folder / file
                path.write_text(path.read_text(encoding="utf-8").split("!verify")[0], encoding="utf-8")
            elapsed, entry = run(cli, folder, "-O0", "--no-cache")
            assert reference == [(folder / f"build/projection.{ext}").read_bytes() for ext in ("svg", "wav")]
            summaries["without_claims"] = entry
            times.setdefault("without_claims", []).append(elapsed)
            assert summaries["optimized"]["svg_bytes"] < summaries["original"]["svg_bytes"]
            for name, cached in [("cold", False), ("tone", True), ("camera", False)]:
                assert summaries[name]["cached_motion"] == summaries[name]["cached_optimization"] == cached
                assert summaries[name]["cached_audio"] == (name == "camera")
    for name, values in times.items():
        summaries[name]["median_seconds"] = statistics.median(values)
        summaries[name]["seconds"] = values
    print(json.dumps({"runs": args.runs, "ring": checks, "projection": summaries}, indent=2))


if __name__ == "__main__":
    main()
