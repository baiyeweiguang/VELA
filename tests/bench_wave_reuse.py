"""Compare two standalone release builds with identical WAV export workloads.

python tests/bench_wave_reuse.py --before /tmp/vela-old --after target/release/vela \
    --runs 5 --json wave-results.json [--scene project/score.vela]
"""

import argparse
import json
import os
import platform
import subprocess
import sys
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory
from time import perf_counter


PRELUDE = """vela! 0.8;
import {gain,pan,sine,white,mix,delay,lowpass,stereo,pcm} from "std:audio";
"""
SHARED = "const w=lowpass(mix(sine(261),sine(392),white(5)),800);"
CASES = {
    "whole": (SHARED, "w", ".15"),
    "prefix": ("const w=stereo(lowpass(white(24),600),sine(444));", "w", ".25-i%4*.04"),
    "gain_pan": (SHARED, "pan(gain(w,.4+i/300),i%2?.4:-.6)", ".15"),
    "filters": ("const w=mix(sine(261),sine(392),white(5));", "lowpass(w,200+i*35)", ".15"),
    "rebuilt": ("", "lowpass(mix(sine(220+i%5),sine(440),white(i%3)),1800)", ".15"),
    "distinct": ("", "lowpass(mix(sine(220+i),sine(440+i),white(i)),1800)", ".15"),
    "unique_sine": ("", "sine(220+i)", ".15"),
    "tiny": ("", "sine(220+i)", ".0005"),
    "callback": ("", "gain(sine(220+i),s=>Math.exp(-4*s))", ".15"),
}


def scenes(folder, extra):
    for name, (decl, expr, duration) in CASES.items():
        path = folder / (name + ".vela")
        count, interval = (3000, ".0005") if name == "tiny" else (112, ".125")
        channels = 2 if name in ("prefix", "gain_pan") else 1
        path.write_text(PRELUDE + decl + f"""
            svg! {{
                for(let i=0;i<{count};i++){{
                    sound! $(pcm({duration},gain({expr},.07),{channels})) begin=$(i*{interval});
                }}
            }}""", encoding="utf-8")
        yield path
    yield from sorted((Path(__file__).resolve().parents[1] / "examples/audio").glob("*.vela"))
    yield from extra


def measure(binary, scene, output, rate, verify=False):
    cmd = [binary, "export", scene, "--sample-rate", str(rate), "-o", output]
    if scene.stem == "west-lake":
        cmd.extend(["--max-allocation", "30000M", "--max-steps", "2000M", "--projection-digits", "2"])
    if verify:
        cmd.extend(["--manifest", output.with_suffix(".json")])
    start = perf_counter()
    rss = None
    with subprocess.Popen(cmd) as child:
        if hasattr(os, "wait4"):
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
            rss = usage.ru_maxrss / (1024**2 if sys.platform == "darwin" else 1024)
        if child.wait():
            raise RuntimeError(f"Export failed for {scene} using {binary}")
    return (perf_counter() - start) * 1000, rss


def check(paths):
    a, b = [json.loads(p.with_suffix(".json").read_bytes()) for p in paths]
    for key in ("budget_used", "output_sha256", "random_calls", "random_position", "verification"):
        if a.get(key) != b.get(key):
            raise RuntimeError(f"Mismatched {key}")
    for key in ("frames", "pcm_sha256", "events", "peak", "sample_calls", "clipped_frames"):
        if a["audio"][key] != b["audio"][key]:
            raise RuntimeError(f"Mismatched audio.{key}")
    if paths[0].read_bytes() != paths[1].read_bytes():
        raise RuntimeError("Mismatched encoded WAV")
    return b["audio"]["pcm_sha256"], b.get("wave_reuse", {})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--after", type=Path, required=True)
    parser.add_argument("--scene", type=Path, action="append", default=[])
    parser.add_argument("--rate", type=int, choices=(44100, 48000), default=48000)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--json", type=Path)
    options = parser.parse_args()
    if options.runs < 1:
        parser.error("--runs must be positive")
    binaries = [options.before.resolve(), options.after.resolve()]
    report = {"platform": platform.platform(), "sample_rate": options.rate, "results": []}
    # VELA confines module imports to the current project directory.
    with TemporaryDirectory(dir=Path.cwd()) as tmp:
        outputs = [Path(tmp) / name for name in ("before.wav", "after.wav")]
        for scene in scenes(Path(tmp), options.scene):
            # Untimed warm-up checks the float32 mix and the final WAV.
            for binary, output in zip(binaries, outputs):
                measure(binary, scene, output, options.rate, verify=True)
            digest, stats = check(outputs)
            rows = [[], []]
            for i in range(options.runs):
                for k in (i % 2, 1 - i % 2):
                    rows[k].append(measure(binaries[k], scene, outputs[k], options.rate))
            old, new = [median(t for t, _ in row) for row in rows]
            rss = [median(m for _, m in row) if row[0][1] is not None else None for row in rows]
            report["results"].append(dict(scene=scene.name, pcm_sha256=digest, wave_reuse=stats,
                                          ms=[old, new], rss_mib=rss, trials=rows))
            memory = f"{rss[0]:6.1f} → {rss[1]:6.1f} MiB" if rss[0] is not None else ""
            print(f"{scene.stem:16} {old:8.2f} → {new:8.2f} ms  {old/new:5.2f}×  {memory}", flush=True)
            if options.json:
                options.json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
