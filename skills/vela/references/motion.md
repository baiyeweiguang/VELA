# VELA · Motion

Put SVG animation children on the target. Use SVG durations such as `2s`. A normal `animate` can use `from` and `to` without a timeline. Use `!timeline` inside `svg` to share timing. Explicit animation attributes override inherited defaults.

```vela
!vela 0.6;
const ts=[0,8.4,12];
svg "0 0 120 60" {
  !timeline $ts fill=freeze {
    circle 18 30 6 fill=#168197 {
      animate cx values=$(t=>18+84*t);
      animate r values=$([6,10,6]);
      animate opacity calcMode=discrete values=$(ts.map(s=>s<8.4?0:1));
    }
  }
}
```

- `!timeline $ts` takes 2–2049 nondecreasing absolute seconds. First and last set start and end. Omit `begin`, `dur`, `samples` and `keyTimes`. Use `t` for normalized progress and `ts.map(...)` for cuts at authored times.
- `samples=N` (default 48) calls `(t,i)` at `t=i/N` including both ends. For uneven sampling use `!timeline dur=2s keyTimes=$([0,.2,.5,1])`. Match endpoint poses for seamless loops.
- A `values` array with one item per explicit mark or key time inherits that schedule unless paced. Element `keyTimes` wins. Nest vectors. Path commands and point counts must match for continuous interpolation. Use `calcMode=discrete` for abrupt changes.
- Inside a timeline pass a function to `values` on animate, animateTransform or animateMotion, or to the target's 2D `transform`. For unchanged `ts` and matching samples, `ts[i]` gives absolute seconds. Return a transform string or six numbers in SVG matrix order. Use `rotate(...)` with the full angle for multiple turns. Avoid `type=matrix` on animateTransform and `calcMode=paced` on sampled values.
- Put sound events outside repeating timelines. The audio clock uses seconds.
