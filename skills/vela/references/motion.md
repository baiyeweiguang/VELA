# VELA 0.5 · Motion

Put SVG animation children on the target. Use SVG durations such as `2s`. A normal `animate` can use `from` and `to` without a timeline. Use `!timeline` inside `svg` to share timing or sample functions. Explicit animation attributes override inherited defaults.

```vela
!vela 0.5;
svg "0 0 120 60" {
  !timeline dur=2s samples=24 repeatCount=indefinite {
    circle 18 30 6 fill=#168197 {
      animate cx values=$(t=>60-42*Math.cos(2*Math.PI*t));
      animate r values=$([6,10,6]) keyTimes=$([0,.4,1]);
    }
  }
}
```

- `samples=N` (default 48) gives N intervals and N+1 calls to `(t,i)` with `t=i/N`. Match endpoint poses for a seamless loop. Use `!timeline dur=2s keyTimes=$([0,.2,.5,1])` for uneven function samples.
- `!timeline $ts` takes 2–2049 nondecreasing absolute seconds. First and last set start and end. Each mark samples the function at normalized progress `t` and index `i`. Omit `begin`, `dur`, `samples`, `keyTimes` on this timeline.
- Inside a timeline, pass a function to `values` on animate, animateTransform or animateMotion, or to the target's 2D `transform`. Return the value for one instant. A transform can return a string or six numbers in SVG matrix order. For multiple turns return a `rotate(...)` string with the full angle. Avoid `type=matrix` on animateTransform and `calcMode=paced` on sampled values.
- For explicit `values` arrays put `keyTimes` on the animation itself. Match counts, start at 0, end at 1 for linear interpolation, and keep times nondecreasing. Nest one array per vector keyframe. Path commands and point counts must match for continuous interpolation. Use `calcMode=discrete` to switch incompatible shapes.
- Put sound events outside repeating timelines. The audio clock uses seconds.
