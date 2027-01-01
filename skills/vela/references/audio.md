# VELA · Audio

## Event syntax

`sound! $pcm begin=1s;` schedules a PCM source at an absolute time. The default start is zero. A source provides sampleRate, channels, frames and read(start,count) returning count × channels interleaved Float32 samples. Reads may arrive out of order.

```vela
vela! 0.9;
import {pcm} from "std:audio";
const tone=pcm(.5,s=>.2*Math.sin(2*Math.PI*440*s));
svg! { sound! $tone track=1 begin=1s; }
```

## `std:audio`

`pcm(duration,wave,channels=1,begin=0)` adapts a wave to a PCM source. `noise` returns one sample. Frequency, duty, gain, pan and Q accept numbers or mono callbacks.

When migrating adjacent waves, reuse one onset value in both calls, as in `const at=5ms; sound! $(pcm(5ms,s=>.5,begin:at)) begin=$at;`. The adapter rounds absolute endpoints. A prepared PCM source always keeps its frame count.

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
| `sample(data,rate=sampleRate)` | Interpolated mono or stereo pairs. |
| `mdct(data)` | [Grouped spectra](mdct.md) |

Both `read` and `sample` expose `.duration` in seconds, `.sampleRate`, `.frames` and `.channels`.

```text
import {read} from "std:audio";
const line=read("./voice.wav");
svg! { sound! $line begin=1s; }
```

A swept cutoff with `lowpass(saw(110),envelope([[0,3000],[.2,500]]))` falls over 200 ms.

Build waves once. Events reset DSP state. Shared nodes like w in `stereo(w,w)` run once per frame. Callback writes stay within the event. Read files and call JS before sampling. Direct stateful calls require sequential `(n/sampleRate,n)` from n=0.

## Example · Synchronized pulse

`mix.preClipPeak` measures peak before clipping. [Export](cli.md) supports WAV, HTML and MP4.

```vela
vela! 0.9;
import {pcm,sine,fade,gain,pan} from "std:audio";
const tone=pan(fade(gain(sine(440hz),-14db),.25,.005,.1),.5);
svg! "0 0 80 40" {
  circle! 40 20 $(keyframes(time,[[.5,8],[.55,16],[.75,8]])) fill=#168197;
  sound! $(pcm(.25,tone,2)) begin=.5s;
}
verify! {mix.preClipPeak ≤ .25;}
```
