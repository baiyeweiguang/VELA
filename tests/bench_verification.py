"""Measure verification and assert independent SVG and WAV proof reuse."""

import argparse
import json
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REUSE = """vela! 0.9;
import {pcm} from "std:audio";
params! (x:ℝ[1,9]=3, tone:ℝ[0,1]=.2)
svg! "0 0 10 10" width=10 height=10 {
  circle! $x 5 1 id=dot;
  sound! $(pcm(100ms,s=>tone));
}
verify! {mix.preClipPeak≤1;}
verify! artifact {@dot(0).center=[x,5]; wav.peak≤1;}
"""


def run(cli, folder, *args):
    start = time.perf_counter()
    subprocess.run([cli, *args, "--manifest", "report.json"], cwd=folder, check=True)
    seconds = time.perf_counter() - start
    report = json.loads((folder / "report.json").read_text(encoding="utf-8"))
    claims = report["verification"]["claims"]
    assert claims and all(c["status"] == "proved" for c in claims)
    return seconds, claims


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=ROOT / "target/release/vela")
    parser.add_argument("--runs", type=int, default=3)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    cli = args.cli.resolve()
    examples = ROOT / "examples/verification"
    cases = {
        "cold": ([], [False, False, False]),
        "tone": (["--param", "tone=.35"], [False, True, False]),
        "position": (["--param", "tone=.35", "--param", "x=5"], [False, False, True]),
    }
    times = {}
    for _ in range(args.runs):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for name in ("ring", "projection"):
                elapsed, claims = run(cli, folder, "check", examples / f"{name}.vela")
                if name == "ring":
                    assert len(claims) == 8
                times.setdefault(name, []).append(elapsed)
            (folder / "reuse.vela").write_text(REUSE, encoding="utf-8")
            for name, (options, hits) in cases.items():
                elapsed, claims = run(cli, folder, "export", "reuse.vela", *options)
                assert [c["cached"] for c in claims] == hits, name
                times.setdefault(name, []).append(elapsed)
            ring = (examples / "ring.vela").read_text(encoding="utf-8")
            (folder / "collision.vela").write_text(ring.replace("R=100", "R=5"), encoding="utf-8")
            result = subprocess.run([cli, "check", "collision.vela", "--json-errors"],
                                    cwd=folder, capture_output=True, text=True)
            error = json.loads(result.stderr)
            assert result.returncode and error["code"] == "E_VERIFY"
            assert error["verification"]["status"] == "counterexample"
    print(json.dumps({name: {"seconds": values, "median_seconds": statistics.median(values)}
                      for name, values in times.items()}, indent=2))


if __name__ == "__main__":
    main()
