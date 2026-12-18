# VELA · Motion

Nest SVG animations inside the target. A single animation can use `from`, `to` and `dur=2s`. In macro arguments pass seconds as `2` or an SVG duration as `"2s"`.

```vela
!vela 0.7;
macro pulse(seconds){
  circle 60 10 5 {
    animate opacity values="1;0.2;1" dur=$seconds repeatCount=indefinite;
  }
}
const ts=[0,8.4,12];
svg "0 0 120 60" {
  pulse(2);
  !timeline $ts fill=freeze {
    circle 18 30 6 fill=#168197 {
      animate r values=$([6,10,6]);
      animate cx values=$(t=>18+84*t);
      animate opacity calcMode=discrete values=$(ts.map(s=>s<8.4?0:1));
    }
  }
}
```

## Share timing

Inside `svg`, `!timeline` supplies defaults. Explicit animation attributes win.

- `!timeline $ts` takes 2–2049 nondecreasing absolute seconds. First and last set start and end. Omit `begin`, `dur`, `samples` and `keyTimes`. Use `ts.map(...)` for cuts at authored times.
- `samples=N` (default 48) calls `(t,i)` at `t=i/N` including both ends. For uneven sampling use `!timeline dur=2s keyTimes=$([0,.2,.5,1])`. Match endpoint poses for seamless loops.
- A `values` array with one item per explicit mark or key time inherits that schedule unless paced. Element `keyTimes` wins. Nest vectors. Path commands and point counts must match for continuous interpolation. Use `calcMode=discrete` for abrupt changes.
- Put sound events outside repeating timelines. The audio clock uses seconds.

## Sample motion

Inside a timeline pass a function to `values` on animate, animateTransform or animateMotion, or to the target's 2D `transform`. `t` is normalized progress. For unchanged `ts` and matching samples, `ts[i]` gives absolute seconds.

For `transform`, return a string or six numbers in SVG matrix order. Use the full angle for multiple turns, e.g. ``transform=$(t=>`rotate(${720*t} 60 30)`)``. Avoid `type=matrix` on animateTransform and `calcMode=paced` on sampled values.
