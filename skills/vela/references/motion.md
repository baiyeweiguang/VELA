# VELA · Motion

## Observe any frame

Use `time` in seconds. One optional file-level `duration! …;` sets default playback length. It leaves observation time and local clocks unchanged.

```vela
vela! 0.9;
duration! 4s;
const m=timeline(time,{duration:2,loop:true});
const x=keyframes(m.progress,[[0,20],[.5,100],[1,20]],{easing:"ease-in-out"});
svg! "0 0 120 60" {
  rect! -10 -5 20 10 transform=$(translate(x,30)*rotate(360*m.progress)) fill=teal;
}
```

- `timeline(time,2)` plays once. Optional `begin` defaults to 0. Read `.time`, `.progress`, `.iteration` or `.active`. A single cycle holds both ends and is active on `[begin,begin+duration)`.
- `keyframes` takes nondecreasing times. Equal stamps cut to the last value. Use `{mode:"discrete"}` for steps or ease each interval with a preset, `[x1,y1,x2,y2]` or a pure function fixing 0 and 1.
- Matrices act right to left. `rotate` uses degrees. Compose with `scale(s)` or `scale(x,y)`.

## Delivery

- `vela build scene.vela` keeps the scene executable. Supply a `.vela` or `.vprog` file to [export](cli.md).
- `-o pose.svg --start 0` requests one vector pose. PNG defaults to zero.
- `-o scene.svg` uses exact tracks when possible and samples other motion over the declared duration. Use `duration! 4s repeatCount=indefinite;` to loop SVG. Inside a circle, `animate! cx from=1 to=9 dur=2s begin=click;` starts on click. HTML requires seekable motion.
- `-o scene.mp4 --fps 30` evaluates each frame at `start + i/fps`. Put FFmpeg on PATH. Use `--duration` to select a clip length.
