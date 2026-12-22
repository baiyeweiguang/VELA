# VELA · Audio

## Event syntax

```text
!sound [<track>] <duration> $<wave> [begin=<time>];
!sound [<track>] $<marks> $<wave>;
```

```vela
!vela 0.8;
svg { !sound 1 500ms $(s=>.2amp*Math.sin(2*Math.PI*440hz*s)) begin=1s; }
```

- Track 0–255 (default 0). Positive duration. Absolute start defaults to [timeline](motion.md) begin or zero. 2D content only, outside timelines with repeats, `repeatDur` or `end`.
- Marks span ≥ 1 sample over 2–2049 nondecreasing absolute seconds ≥ 0. No `begin`. Intermediate marks do not restart the wave.
- `(s,n) => number` or `[L,R]`. Finite samples, fixed channel count. Local `s=n/sampleRate` starts at frame 0. Mark i falls at `ts[i]-ts[0]`.
- `500ms=.5s`, `440hz=440`, `.5amp=.5`, `-6db≈.501` amplitude.

## `std:audio`

Named imports return waves except `noise` (one sample). Frequency, duty, gain, pan and Q accept numbers or mono callbacks.

| Signature | Result and bounds |
|---|---|
| `sine(freq)`, `saw(freq)`, `triangle(freq)`, `square(freq,duty=.5)` | Mono, 0 ≤ freq ≤ sampleRate/2, 0 < duty < 1 |
| `white(seed=0)`, `pink(seed=0)`, `noise(n,seed=0)` | Deterministic noise independent of `Math.random()`. n and seed are nonnegative safe integers |
| `fade(w,d,a=.005,r=.02)` | Attack a and release r within duration d in seconds |
| `envelope(points)` | Linear interpolation of `[[seconds,value],...]` at increasing times. Holds endpoints |
| `gain(w,value)`, `mix(...waves)` | Multiply amplitude, sum without normalization |
| `pan(w,p)`, `stereo(left,right)` | Mono position −1 to 1 (left to right), or pair two mono waves |
| `lowpass(w,f,q=.707)`, `highpass(w,f,q=.707)`, `bandpass(w,f,q=1)`, `notch(w,f,q=1)` | 0 < f < sampleRate/2, Q from .001 to 1000 |
| `delay(w,time,feedback=0,mix=.5)`, `reverb(w,decay=1.5,mix=.25)` | Seconds, wet fraction 0–1. Echoes end at the event boundary |
| `read(path)` | Project-local mono/stereo WAV (PCM 8/16/24/32 or float32) |
| `sample(data,rate=sampleRate)` | Interpolated mono or stereo pairs. `sample(pcm,rate,2)` for [interleaved floats](interop.md#meshes-and-pcm) |
| `mdct(data)` | [Grouped spectra](mdct.md) |

Both `read` and `sample` expose `.duration` in seconds, `.sampleRate`, `.frames` and `.channels`.

```text
import {read,gain} from "std:audio";
const line=read("./voice.wav");
svg { !sound 3 $line.duration $(gain(line,-3db)) begin=1s; }
```

A swept cutoff with `lowpass(saw(110),envelope([[0,3000],[.2,500]]))` falls over 200 ms.

Build waves once. Events reset DSP state. Shared nodes like w in `stereo(w,w)` run once per frame. Closures retain captured variables. Direct stateful calls require sequential `(n/sampleRate,n)` from n=0.

## Example · Synchronized pulse

`mix.preClipPeak` measures peak before clipping. [Export](cli.md) supports WAV, HTML and MP4.

```vela
!vela 0.8;
import {sine,fade,gain,pan} from "std:audio";
const tone=pan(fade(gain(sine(440hz),-14db),.25,.005,.1),.5);
svg "0 0 80 40" {
  const ts=[.5,.55,.75];
  !timeline $ts {
    circle 40 20 8 fill=#168197 { animate r values=$([8,16,8]); }
  }
  !sound 1 $ts $tone;
}
!verify {mix.preClipPeak ≤ .25;}
```
