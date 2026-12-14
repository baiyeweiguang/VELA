# VELA 0.4 · Audio

In 2D SVG content use `!sound [track] duration $fn [begin=time];`. Omit track for 0 or give an integer from 0 to 255. Use seconds or `ms`. Absolute begin defaults to the enclosing timeline's begin or zero. For shared timing, `!sound 1 $ts $fn;` uses the first and last absolute seconds of the same array as `!timeline $ts`. Use 2–2049 nonnegative, nondecreasing numbers spanning at least one sample. Omit `begin`. Intermediate marks do not restart the sound. Keep audio outside timelines with repeats, `repeatDur` or `end`. Use a loop to schedule repeated events.

```vela
!vela 0.4;
function tone(s,n){
  const envelope=.2*(1-s/.25);
  return envelope*Math.sin(2*Math.PI*440*s);
}
svg "0 0 80 40" {
  const ts=[.5,.55,.75];
  !timeline $ts {
    circle 40 20 8 fill=#168197 { animate r values=$((t,i)=>[8,16,8][i]); }
  }
  !sound 1 $ts $tone;
}
```

The callback receives local seconds and zero-based sample index, with `s=n/sampleRate`. Mark `i` occurs at local time `ts[i]-ts[0]`. Return a finite number for mono or `[L,R]` for stereo consistently throughout one event. Keep the sum of all simultaneous voices in [−1,1] per channel. `noise(n,seed)` uses nonnegative safe integers and is independent of Math.random().

`compile` emits SVG and can skip waveform sampling. Use `check` for full audio validation. Use `python -m vela export scene.vela -o scene.html` for playback or change the suffix to `.wav` for audio. Set `--duration 6` for a six-second HTML export of an infinitely looping visual. For interactive SVG, scripts or external assets, export separate SVG and WAV files with `python -m vela export scene.vela --format assets -o build/scene`.
