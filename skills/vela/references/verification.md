# VELA · Verification

Verification can prove geometric relationships throughout an animation, reducing the need for visual checks with Playwright or similar tools.

## Scope

| Form | Evidence |
|---|---|
| `verify! { … }` | Current bindings, structure, schedule and selected mix |
| `verify! ideal { … }` | Pure expressions across admissible inputs or bounded library arguments |
| `verify! artifact { … }` | Decoded SVG or PCM16 WAV of this build |

### Inputs and operators

One optional `params!` after imports. Defaults and [CLI](cli.md) overrides must satisfy domains (`ℕ` includes 0, `ℤ`, `ℝ`) and `where`.

```vela
vela! 0.9;
params! (N: ℕ[3,100]=12, R: ℝ[2,10]=5) where { R < N*2; }
const r: ℝ(0,2] = R/(2*N);
svg! { circle! 0 0 $r; }
verify! { 0 < r < R; }
verify! ideal { N ≥ 10 → r ≤ R/20; }
```

Symbols include `= ≠ < ≤ > ≥ ∧ ∨ ¬ → ↔ π ‖v‖`. In claims `^` takes integer powers 0–32 and `%` gives nonnegative residues for positive integer moduli.

## Quantifiers

```vela
vela! 0.9;
const a=[3,5,8], N=a.length;
svg! {}
verify! {
  ∀ i,j:Fin(N), i ≠ j → a[i] ≠ a[j];
  ∃ i:Fin(N), a[i] > 0;
}
```

`Fin(N)` spans 0 through N−1. Use a comma for one claim. A `∀` block takes braces directly and may start with independent `let` bindings to `@` observations.

### Moving disks

```vela
vela! 0.9;
const T=2;
svg! "0 0 100 60" width=100 height=60 {
  circle! $(keyframes(time,[[0,20],[1,50],[2,20]])) 30 5 id=a;
  circle! 80 30 5 id=b;
}
verify! artifact {
  ∀ t ∈ [0,T), dist(@a,@b) > 8;
  ∀ t ∈ [0,T) {
    let A = @a.center;
    ‖A-[20,30]‖ ≤ 30;
    @a ∩ @b = ∅;
  }
}
```

Only `∀ t ∈ …` supplies implicit seconds. Explicit `@a(0)` overrides t. `@("b"+i)` computes an ID. `@svg` selects the root unless shadowed.

Fixed-viewport circles expose `.center .x .y .r`. Touching counts as intersection. `P ∈ @a` and `@a ⊆ @b` include boundaries. For a pure position function, `∀ t ∈ [0,T), ‖@a.center-pos(t)‖ ≤ px(.1);`

## Regions and endpoints

```vela
vela! 0.9;
svg! "0 0 100 60" {
  line! 5 20 40 20 id=tow stroke=blue;
  rect! 40 10 20 20 id=boat stroke=red;
}
verify! artifact {
  ∀ t ∈ [0,2) {
    @tow.end ∈ @boat;
    dist(@tow.start,@boat) ≥ 30;
    @boat.painted ⊆ svg.viewport;
    [50,20] ∈ @boat.visible;
  }
}
```

| Form | Meaning |
|---|---|
| `.start .end` | Root points of lines, polylines or one open path, including matching morphs |
| `@a`, `@a.painted` | Geometry, or fill and stroke before clipping, including static gradients. A static `pattern` may have holes, so its shape gives only an outer bound. Groups form unions |
| `@a.visible` | Paint inside the viewport after user-space clips and opaque covers. Translucent overlays preserve it |
| `∩ ∪ ∖ ᶜ ∈ ∉ ⊆ ⊇ ⊂ ⊃` | Planar sets. `svg.viewport ∖ @a` stays in frame |
| `area(A ∩ B)` | Fixed rectilinear regions. Touching may have zero area |

Béziers and compound paths use conservative bounds. `@band ⊆ @ribbon` supports synchronized morphs. Clips bound `.visible`. Points can prove contact with filled ellipses. A translated `M…A…` circular stroke supports `.painted` contact with `fill=none`, round caps and no dashes. Filters and masks can yield `unknown`.

```text
∀ t ∈ [0,T) {
  dist(@bill,@fishCap) ≥ 6;
  @wing ∩ @grip ≠ ∅;
  @eye*[0,0] ∈ @eye.visible;
  @scarf.painted ⊆ svg.viewport;
  @stripes.visible ⊆ @scarf;
  @stripes.visible ≠ ∅;
}
```

Containment permits empty paint. The last line rules out total occlusion.

## Anchors and loop seams

```vela
vela! 0.9;
duration! 2s;
svg! "0 0 80 80" width=80 height=80 {
  g! transform="translate(40 40)" {
    g! id=drive transform=$(rotate(180*time)) {
      g! id=arm { line! 0 0 30 0 stroke=teal; }
      g! id=pin transform="translate(30 0)" { rect! -4 -2 8 4 rx=1; }
    }
  }
}
verify! artifact {
  ∀ t ∈ [0,2) {
    ‖@drive.arm*[30,0]-@drive.pin*[0,0]‖ ≤ .01;
    ‖@drive.pin*[0,0]-@drive*[0,0]‖ = 30;
  }
  @drive(0) ≈ @drive(2⁻);
  @drive′(0) = @drive′(2⁻);
  svg(0) = svg(2⁻);
}
```

`@id*[x,y]` maps a local anchor to root coordinates. The shared rotation cancels, proving a fixed radius of 30. For repeated motion, `[0,T)` with the full scene duration covers every cycle, including intermediate resets.

`T⁻` reads the left limit, `T` the right side. With `begin=1s`, `@a(1⁻)` reads the base pose. With `begin="-750ms"`, `@a(0)` starts 0.75 s into the track. Checks include splines and rounded corners.

| Quantity | Bounds |
|---|---|
| Geometry and paint | `=` exact, `≈` allows 0.15 displacement and stroke width change each, 1/255 per premultiplied RGBA channel. Normalized dash pattern and phase must match |
| `svg(0) ≈ svg(T⁻)` | Composited viewport, 1/255 per channel. Axis-aligned solid fills or matching layers, including exactly aligned scrolling copies |
| Geometry only | `‖@a(0)-@a(T⁻)‖ ≤ px(.1);` |
| Velocity | `=` or `‖@a′(0)-@a′(T⁻)‖ ≤ 5;` in root units/s. No `≈` |

`≈` uses CSS px for fixed width and height, otherwise root units. Explicit `px(e)` requires a fixed viewport. Position and velocity failures show paired vectors and Δ where available. `numeric_precision` means the error interval straddles the limit.

## Structure and audio

This track-selection regression requires a PCM sink with a named track argument. Keep the track claim when testing a provider that supports it.

```vela
vela! 0.9;
import {sample} from "std:audio";
const tone=sample(Array.from({length:2400},(_,i)=>.1*Math.sin(2*Math.PI*440*i/48000)),48000);
svg! {
  circle! 8 8 4 id=dot;
  sound! $tone track=1;
}
verify! { svg.has("dot"); audio.events[0].track = 1; mix.preClipPeak ≤ .9; }
verify! artifact { wav.frames > 0; wav[0,0] = 0; }
```

- `svg` · `count(tag) unresolved duplicateIds`
- `audio.events` · `length`, indexed `selected startFrame endFrame frames` (end exclusive)
- `mix` · `peakFrame peakChannel clippedFrames frames`
- `wav` · `sampleRate duration channels peak`, signed PCM16 at zero-based frame and channel

## Manifest · `verification.claims`

`proved` covers the stated domain. `interval_checks` gives distance bounds and guaranteed margins. A `counterexample` has a `witness` with time and source when known. For a failed gap, `comparison.closest` can show a candidate pair of contour points and `violation_lower` a guaranteed shortfall. `unknown` fails check, release and baseline checks. `diagnostic.sample` is a probe only. `blocked_element` and `local_objects` can narrow a check.
