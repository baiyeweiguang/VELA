"""Compare complete std:audio compiles with and without numeric acceleration.

Run from the repository root with python -m tests.bench_audio. Both runs use the
same Rust audio engine, SVG optimization, sample rate and scene.
"""

import argparse
import platform
from statistics import median
from time import perf_counter

from vela import AudioOptions, compile_media

from .examples import EXAMPLES

CASES = {
    "exponential gain": """vela! 0.8;
        import {gain,sine,mix,pcm} from "std:audio";
        function note(f,v,k){return gain(sine(f),s=>v*Math.exp(-k*s));}
        svg! { sound! $(pcm(250ms,mix(note(220,.3,2.1),note(441,.1,3.7),note(663,.07,6)))); }""",
    "noise + filter + pan": """vela! 0.7;
        import {noise,lowpass,pan,pcm} from "std:audio";
        svg! { sound! $(pcm(100ms,pan(lowpass((s,n)=>.12*noise(n,7),900),.4),2)); }""",
    "chimes": (EXAMPLES / "audio/chimes.vela").read_text(encoding="utf-8"),
    "dense MDCT": """vela! 0.7;
        import {mdct,pcm} from "std:audio";
        const q=Array.from({length:512},(x,k)=>k%7-3);
        const w=mdct([[44100,512,3],[1,-80,Array.from({length:10},()=>[0,[0,...q]])]]);
        svg! { sound! $(pcm(.15s,w)); }""",
}


def measure(source, runs, options):
    timings = [[], []]
    results = [None, None]
    for i in range(runs + 1):
        # Warm each path once and alternate order to reduce timing bias.
        for numeric in (i % 2, 1 - i % 2):
            start = perf_counter()
            result = compile_media(source, numeric=bool(numeric), **options)
            elapsed = perf_counter() - start
            if i:
                timings[numeric].append(1000 * elapsed)
            results[numeric] = result
    ref, fast = results
    if (ref.svg != fast.svg or ref.audio.frames != fast.audio.frames
            or ref.manifest["budget_used"] != fast.manifest["budget_used"]):
        raise RuntimeError("SVG, timing or budget mismatch")
    a, b = (memoryview(r.audio.pcm).cast("f") for r in results)
    error = max(abs(x - y) for x, y in zip(a, b))
    return median(timings[0]), median(timings[1]), error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--rate", type=int, default=48000, choices=(44100, 48000))
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    print(platform.platform(), platform.python_version(), "-O1", args.rate, "Hz")
    options = dict(seed=42, optimization=1, audio=AudioOptions(args.rate))
    for name, source in CASES.items():
        ref, fast, error = measure(source, args.runs, options)
        print(f"{name:22} numeric off {ref:8.2f} ms  on {fast:7.2f} ms  "
              f"{ref/fast:5.1f}x  max PCM error {error:.2g}")


if __name__ == "__main__":
    main()
