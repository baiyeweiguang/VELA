# VELA · Motion

## Animation forms

Nested animations override timeline defaults.

```text
animate <attribute> <fields>;
animateTransform transform <type> <fields>;
animateMotion <path> <fields>;
```

```vela
!vela 0.8;
svg "0 0 60 60" {
  g {
    animateTransform transform rotate from=$([0,30,30]) to=$([360,30,30]) dur=2s repeatCount=indefinite;
    circle 50 30 4;
  }
}
```

Nest vectors in `values` arrays. Continuous paths need matching commands and point counts. No `type=matrix` on `animateTransform`.

## Time and sampling

| Timeline | Schedule |
|---|---|
| `!timeline dur=2s samples=48 { … }` | N intervals (1–2048, default 48), `t=i/N` including endpoints |
| `!timeline dur=2s keyTimes=$([0,.2,1]) { … }` | 2–2049 nondecreasing marks from 0 to 1. Overrides `samples` |
| `!timeline $ts { … }` | 2–2049 nondecreasing absolute seconds ≥ 0 spanning positive time. Replaces `begin dur samples keyTimes` |

In expressions `pulse(320ms)` passes 0.32 seconds. `"320ms"` preserves spelling. Matching `values` arrays inherit marks unless paced or given their own `keyTimes`. [Audio](audio.md) shares absolute marks outside repeating timelines.

### Sampled values

`(t,i)` gets normalized progress and zero-based index. `ts[i]` gives seconds for unchanged shared marks. Animation `values` callbacks exclude paced mode. 2D `transform` returns an SVG string or six matrix numbers. Full angles preserve turns.

```vela
!vela 0.8;
const p=new Path2D("M12 18L36 18");
svg "0 0 60 60" {
  !timeline dur=2s {
    path $p stroke=teal transform=$(t=>`rotate(${720*t} 30 30)`) {
      animate d values=$(t=>p.mapPoints((x,y)=>[x,y+t*x]));
    }
  }
}
```

## Example · Two clocks

Six beats span the timeline. The dot matches [pose and velocity](verification.md) at reset.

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
