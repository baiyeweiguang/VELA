"""Compare complete std:audio compiles with and without the installed DSP kernels.

Run from the repository root with python -m tests.bench_audio. Only the audio
extension is toggled. Keep the same VM, optimization, sample rate and scene.
"""

import argparse
import platform
from statistics import median
from time import perf_counter
from unittest.mock import patch

from vela import AudioOptions, audio_plan, compile_media, mdct

from .examples import EXAMPLES

CASES = {
    "noise + filter + pan": """!vela 0.5;
        import {noise,lowpass,pan} from "std:audio";
        svg { !sound 100ms $(pan(lowpass((s,n)=>.12*noise(n,7),900),.4)); }""",
    "chimes": (EXAMPLES / "audio/chimes.vela").read_text(encoding="utf-8"),
    "dense MDCT": """!vela 0.5;
        import {mdct} from "std:audio";
        const q=Array.from({length:512},(x,k)=>k%7-3);
        const w=mdct([[44100,512,3],[1,-80,Array.from({length:10},()=>[0,[0,...q]])]]);
        svg { !sound .15s $w; }""",
}


def measure(source, runs, options):
    timings = [[], []]
    results = [None, None]
    for i in range(runs + 1):
        # Warm each path once and alternate order to reduce timing bias.
        for native in (i % 2, 1 - i % 2):
            with (
                patch.object(audio_plan, "native", audio_plan.native if native else None),
                patch.object(mdct, "_fft", mdct._fft if native else None),
            ):
                start = perf_counter()
                result = compile_media(source, **options)
                elapsed = perf_counter() - start
            if i:
                timings[native].append(1000 * elapsed)
            results[native] = result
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
    parser.add_argument("--backend", default="python", choices=("python", "cpp"))
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    if audio_plan.native is None or mdct._fft is None:
        parser.error("install the current ./native extension first")
    print(platform.platform(), platform.python_version(), args.backend, "-O1", args.rate, "Hz")
    options = dict(backend=args.backend, optimization=1, audio=AudioOptions(args.rate))
    for name, source in CASES.items():
        ref, fast, error = measure(source, args.runs, options)
        print(f"{name:22} Python {ref:8.2f} ms  C++ {fast:7.2f} ms  "
              f"{ref/fast:5.1f}x  max PCM error {error:.2g}")


if __name__ == "__main__":
    main()
