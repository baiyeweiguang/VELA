# VELA · Audio

In 2D SVG content use `!sound [track] duration $fn [begin=time];`. Omit track for 0 or give an integer from 0 to 255. Use seconds or `ms`. Absolute begin defaults to the enclosing timeline's begin or zero. For shared timing, `!sound 1 $ts $fn;` uses the first and last absolute seconds of the same array as `!timeline $ts`. Use 2–2049 nonnegative, nondecreasing numbers spanning at least one sample. Omit `begin`. Intermediate marks do not restart the sound. Keep audio outside timelines with repeats, `repeatDur` or `end`. Use a loop to schedule repeated events.

```vela
!vela 0.5;
import {sine,fade,gain,pan} from "std:audio";
const tone=pan(fade(gain(sine(440),.2),.25,.005,.1),.5);
svg "0 0 80 40" {
  const ts=[.5,.55,.75];
  !timeline $ts {
    circle 40 20 8 fill=#168197 { animate r values=$((t,i)=>[8,16,8][i]); }
  }
  !sound 1 $ts $tone;
}
```

The callback receives local seconds and zero-based sample index, with `s=n/sampleRate`. Mark `i` occurs at local time `ts[i]-ts[0]`. Return a finite number for mono or `[L,R]` for stereo consistently throughout one event. Keep the sum of all simultaneous voices in [−1,1] per channel.

## Synthesizing audio

Handwritten waves such as `(s,n)=>.15*Math.sin(2*Math.PI*440*s)` need no import. For DSP, import the names you use from `"std:audio"` after the header in each file, including `noise` and `mdct`. This works with Python alone. Use seconds and Hz. Pass the resulting wave to `!sound`.

- **Sources.** `sine(freq)`, `saw(freq)`, `triangle(freq)`, `square(freq,duty=.5)` accept 0 to `sampleRate/2` Hz. Keep duty strictly between 0 and 1. `white(seed=0)` and `pink(seed=0)` return waves. `noise(n,seed=0)` returns one deterministic sample independent of `Math.random()`. Use nonnegative safe integers for n and seed.
- **Control.** `fade(w,d,a=.005,r=.02)` fades in and out over duration d. `adsr(d,a,decay,sustain,r)` returns a linear envelope. Use sustain in [0,1] and fit nonnegative attack, decay and release times within d. `envelope([[s,value],...])` linearly interpolates at increasing local seconds and holds the endpoints.
- **Mixing.** `gain(w,value)` multiplies amplitude. `mix(...waves)` sums without normalization. `pan(w,p)` positions mono audio from −1 (left) to 1 (right). `stereo(left,right)` pairs two mono waves. Use `hz(midi)`, `amp(db)`, `db(positiveAmplitude)` to convert units.
- **Filters.** `lowpass(w,f,q=.707)`, `highpass(w,f,q=.707)`, `bandpass(w,f,q=1)`, `notch(w,f,q=1)`. Use `0<f<sampleRate/2` and q in [.001,1000].
- **Effects.** `delay(w,time,feedback=0,mix=.5)` and `reverb(w,decay=1.5,mix=.25)` take a wet fraction in [0,1]. Leave time in the event for echoes. `compress(w,threshold=-18,ratio=4,attack=.01,release=.1)` uses dB. `limit(w,ceiling=1)` clamps samples. `distort(w,drive=1)` applies soft saturation.
- **Data.** `sample(data,rate=sampleRate)` linearly interpolates mono samples or stereo pairs. Only [typed float arrays](interop.md#typed-arrays) accept a third argument, 1 (mono, default) or 2 (interleaved L,R). Use [`mdct(data)`](mdct.md) for grouped spectra.

Frequency, duty, gain, pan position, filter frequency and Q accept a number or a mono callback. For example, `lowpass(saw(110),envelope([[0,3000],[.2,500]]))` sweeps the cutoff over 200 ms. Build a wave once before sampling. Each `!sound` starts fresh DSP state. Within one graph, a shared wave such as w in `stereo(w,w)` runs once per frame. Handwritten callbacks retain their captured variables. If calling a stateful wave directly, supply sequential `(n/sampleRate,n)` starting at n=0.

## Export

`check` validates audio. `build scene.vela` writes SVG and WAV under `build/`. `-o scene.svg` emits SVG alone and may skip sampling. Use `vela export scene.vela -o scene.html` for playback or `-o scene.wav` for audio. Limit infinite HTML playback with `--duration 6` (seconds). For scripts, interaction or external assets, `--format assets -o build/scene` exports separate SVG and WAV.
