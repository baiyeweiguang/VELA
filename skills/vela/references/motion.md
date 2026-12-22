# VELA · Motion

Nest SVG animations inside the target. Use one vector per endpoint, e.g. `animateTransform transform rotate from=$([0,10,20]) to=$([360,10,20]) dur=2s;`. For path deformation, try `animate d values=$(t=>p.mapPoints((x,y)=>[x,y+t*x]));` inside a timeline. In expressions `2s` and `2000ms` both mean the number `2` in seconds. Write `pulse(4.8s)` or `pulse(320ms)`. Quote `"320ms"` to preserve its spelling.

```vela
!vela 0.8;
macro pulse(seconds){
  circle 60 10 5 id=dot {
    animate cx values="60;80;40;60" dur=$seconds repeatCount=indefinite;
    animate opacity values="1;0.2;1" dur=$seconds repeatCount=indefinite;
  }
}
const beat=2s, ts=[0s,8.4s,12s];
svg "0 0 120 60" {
  pulse(beat);
  !timeline $ts fill=freeze {
    circle 18 30 6 fill=#168197 {
      animate r values=$([6,10,6]);
      animate cx values=$(t=>18+84*t);
      animate opacity calcMode=discrete values=$(ts.map(s=>s<8.4?0:1));
    }
  }
}
!verify {6*beat = ts[2]-ts[0];}
!verify artifact { @dot(0) ≈ @dot(beat⁻); @dot′(0) = @dot′(beat⁻); }
```

## Share timing

Check six beats per timeline. At the loop seam compare pose and velocity (`′`) separately. Explicit animation attributes override `!timeline` defaults.

- `!timeline $ts` takes 2–2049 nondecreasing absolute seconds. First and last set start and end. Omit `begin`, `dur`, `samples` and `keyTimes`. Use `ts.map(...)` for cuts at authored times.
- `samples=N` (default 48) calls `(t,i)` at `t=i/N` including both ends. For uneven sampling use `!timeline dur=2s keyTimes=$([0,.2,.5,1])`.
- A `values` array with one item per explicit mark or key time inherits that schedule unless paced. Element `keyTimes` wins. Nest vectors. Path commands and point counts must match for continuous interpolation. Use `calcMode=discrete` for abrupt changes.
- Put sound events outside repeating timelines. The audio clock uses seconds.

## Sample motion

Inside a timeline pass a function to `values` on animate, animateTransform or animateMotion, or to the target's 2D `transform`. `t` is normalized progress. For unchanged `ts` and matching samples, `ts[i]` gives absolute seconds.

For `transform`, return a string or six numbers in SVG matrix order. Use the full angle for multiple turns, e.g. ``transform=$(t=>`rotate(${720*t} 60 30)`)``. Avoid `type=matrix` on animateTransform and `calcMode=paced` on sampled values.
