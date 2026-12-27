# Compile-time verification

**English** · [简体中文](verification_CN.md)

A property has a subject. The [geometry example](../examples/verification/geometry.vela) proves a family of circles stays on its ideal orbit. The [sound and animation example](../examples/verification/ring.vela) checks the motion actually encoded in SVG. Linear interpolation takes a shortcut across each arc, so an ideal proof alone cannot establish a pixel tolerance.

```vela
!vela 0.8;
!params (N: ℕ[3,100]=12, R: ℝ[2,10]=5, F: ℝ[200,2000]=440hz)
where { 0 < F < sampleRate/2; }

const r: ℝ(0,2] = R/(2*N);
svg { circle 0 0 $r; }
!verify { 0 < r < R; }
!verify ideal { N ≥ 10 → r ≤ R/20; }
```

## Inputs and annotations

After imports, an entry file may declare one `!params (...)` before executable statements or checks. Only these names are externally configurable. Use finite numeric literals for defaults and interval endpoints. The default domain is ℝ. Bare types do not acquire bounds from defaults. `where` combines its clauses with logical AND and can refer to all inputs and the configured `sampleRate`. Validate the complete default tuple, then the complete tuple after overrides, before running user code. Invalid inputs, including contradictory requirements, stop compilation.

| Domain | Values at a checked boundary |
|---|---|
| ℕ, ℤ | Safe integers in binary64, with ℕ including zero and excluding negative values |
| ℝ | Finite numbers |
| ℝ², ℝ³, ℝ⁴ | Arrays of exactly two, three or four finite numbers. File inputs are scalar |
| `ℝ(a,b]` | Greater than a and at most b. Square brackets include, parentheses exclude. Vector bounds apply componentwise |

Annotate simple `const` and `let` bindings, named parameters and results. The VM checks each executed binding, assignment, call and return. It cannot track vector mutations through aliases. Annotations on computed values never narrow the input domain.

## Reading a proposition

Separate claims with semicolons. Comparisons chain. Inside checks `=` compares, `^` raises to an integer power from 0 to 32 and `%` gives the nonnegative residue for an integer and a positive modulus. Use `∧ ∨ ¬ → ↔`, `≠ ≤ ≥`, `π` and `‖v‖`. Ordinary code keeps its JavaScript-style operators.

`∀ i,j:Fin(N), i ≠ j → ...` ranges over all ordered pairs of indices from 0 through N−1. `∃` asks for a witness. Combine groups as in `∀ i:Fin(N), t ∈ [0,T], ...`. Use fresh variable names.

| Scope | Evidence |
|---|---|
| `!verify` | Final entry bindings, emitted structure, schedule and selected mix in this build |
| `!verify ideal` | Pure expressions over every admissible input tuple |
| `!verify artifact` | Decoded SVG or stereo PCM16 WAV for this instance. Export checks the requested assets after encoding, trimming or padding and before publication |

The checker uses rational arithmetic and conservative enclosures. Observed numbers and domain endpoints use their shortest round-tripping decimal values. The ideal subset interprets source decimals mathematically. A proof about an expression alone cannot establish where it was used, the error in ordinary binary64 execution, browser rounding or playback latency.

## Parameter families and libraries

The pure subset includes local constants, fixed numeric vectors, indexing, named calls, arithmetic, ternaries and simple `if` branches that return a value. The checker enumerates small integer ranges, simplifies polynomial identities and bounds real expressions by intervals. On affine paths it uses exact linear elimination, retaining strict inequalities and joint `where` conditions. A candidate counterexample must satisfy the domain and replay the failure. A zero divisor, negative square root or invalid index can refute a claim even inside an apparent identity.

In contracts, `=`, `+` and `-` compare, add and subtract vectors component by component. In ordinary code, `===` and `!==` compare array references, and `+` and `-` follow JavaScript coercion rules. Proofs that depend on array coercion, unresolved reference identity or possible writes to a captured top-level array yield `unknown`.

The rotation rule recognizes matching sine and cosine coordinates with a common radius and phase. For distinct equally spaced indices, the chord is at least 4R/N by concavity of sine. [Recursive branches](../examples/verification/branches.vela) uses induction on natural numbers. For a recurrence `f(0)=b`, `f(n+1)=c+a*f(n)`, the checker establishes an upper bound P/Q by checking Q positive, a nonnegative, bQ ≤ P and cQ+aP ≤ P. This proves the length bound on the recurrence alone.

A library may declare `!verify ideal`. Its checks run in its own scope when imported or checked directly. In a file with an ideal block, annotated top-level scalar constants and functions with bounded scalar parameters and an annotated result also produce obligations, including unused functions. Obligations that exceed enumeration or parameter limits remain in the report as `unknown`. See [lens.vela](../examples/verification/lib/lens.vela) and the [harmonic amplitude bound](../examples/verification/lib/timbre.vela). Unbounded parameters require a supported rule or explicit quantification over a bounded region.

## Measurements

In `!verify artifact`, `a` reads a source variable and `@a` selects the final SVG element by ID. Use `@("b"+i)` for a computed ID. Only `∀ t ∈ …` establishes implicit time in seconds. Nested `Fin(N)` indices preserve it. Read the center with `@a.center` and coordinates with `@a.x` and `@a.y`. Explicit times take precedence, as in `@a(0).center` and `@a(T⁻).center` (left limit). Outside this scope, specify the time for dynamic observations. A constant radius `@a.r` needs no time. An explicit time in `@a(t).r` must still be valid.

For a circle, `@a` denotes the closed disk. Touching counts as intersection. Both `P ∈ @a` and `@a ⊆ @sky` include the boundary. Use `[0,T)` for one complete cycle matching the animation period. A universal block may start with independent `let` observations whose names do not shadow enclosing quantifiers. This fragment assumes circles a and b with period T.

```text
!verify artifact {
  ∀ t ∈ [0,T) {
    let A = @a.center;
    let B = @b.center;
    ‖A-B‖ > @a.r+@b.r;
    @a ∩ @b = ∅;
  }
}
```

Existing checks can still use `svg.point`, `radialError`, `centerError`, `separated`, `trajectoryError`, `audio.eventCount`, `event(i)`, `wav.sample(i,c)`.

| Expression | Meaning |
|---|---|
| `a.length`, `a[i]` | Entry array length and zero-based numeric element. Element snapshots are limited to 65,536 numbers per build |
| `svg.has(id)`, `svg.count(tag)`, `svg.unresolved`, `svg.duplicateIds` | Exactly one matching ID, element count, unresolved references and duplicate IDs |
| `audio.events.length`, `audio.events[k].track`, `.selected`, `.startFrame`, `.endFrame`, `.frames` | Events indexed from zero in submission order. The end frame is exclusive |
| `mix.preClipPeak`, `mix.peakFrame`, `mix.peakChannel`, `mix.clippedFrames`, `mix.frames` | Absolute peak before clamping, its location, hard-clipped frame count and total mixed frames |
| `wav.frames`, `wav.sampleRate`, `wav.duration`, `wav.channels`, `wav.peak`, `wav[i,c]` | Decoded frames, rate, seconds, channel count, absolute peak and signed sample. Divide PCM16 by 32768. Indices start at zero |
| `frameError(t,fps)` | Distance in seconds to the nearest frame on a uniform clock starting at zero |
| `@arm(t)*[x,y]` | Local point in root user coordinates at t seconds, decoded from the final SVG. Use `[0,0]` for the local origin or pass a two-coordinate vector P |
| `∀ t ∈ [0,T), \|‖@a.center‖-R\| ≤ px(e)` | Maximum deviation from radius R about the SVG origin over a cycle |
| `‖@a(t).center-[x,y]‖ ≤ px(e)` | Distance from (x,y) at time t in seconds |
| `∀ t ∈ [0,T), dist(@a,@b) > gap` | Strict separation of two disks throughout a cycle. Use a nonnegative gap |
| `∀ t ∈ [0,T), ‖@a.center-f(i,t)‖ ≤ px(e)` | Maximum distance to the pure two-coordinate function `f(i,t)` over a cycle. Omit i for `f(t)`. The final argument is time in seconds |

Inside a drawing, use `getLocalMatrix()*[x,y]` for parent coordinates or `getCTM()` for the cumulative matrix. To check the exported motion, name the elements and use the same local anchors. This example checks their separation throughout one period.

```vela
!vela 0.8;
svg "0 0 100 100" {
  g id=drive transform="translate(50 50)" {
    animateTransform transform rotate from=0 to=360 dur=2s repeatCount=indefinite additive=sum;
    g id=arm transform="translate(25 0)" {circle 0 0 3;}
    g id=pin {circle 25 0 1;}
  }
}
!verify artifact {
  ∀ t ∈ [0,2], ‖@arm*[0,0]-@pin*[25,0]‖ ≤ .01;
  @drive(0) ≈ @drive(2⁻);
  @drive′(0) = @drive′(2⁻);
}
```

`@arm*[x,y]` maps coordinates only. Shape attributes such as cx, path outlines, paint, visibility and screen pixels are separate. It handles nested translations, scales, rotations, skews (`skewX`, `skewY`) and static matrix transforms, with linear or spline `animateTransform` repeating indefinitely (`from/to` or `values`, optional strictly increasing `keyTimes` and `additive=sum`). For distances at the same time, the checker cancels equal translations and rotations across independent groups. It combines linear motion and rotations symbolically between keyframes, then falls back to conservative interval bounds with subdivision. It checks the left limit and the reset at each repeat separately. A counterexample includes a concrete time. Unsupported chains such as CSS transforms, nested viewports or `animateMotion` yield unknown.

Numeric `begin` offsets in seconds or milliseconds shift each supported track. For `begin="-750ms"` the first frame is already 0.75 s into playback. For `begin=1s`, `@a(1⁻)` reads the underlying value and `@a(1)` reads the first keyframe. The same clock drives anchors, contours, poses and one-sided velocities. Event starts and unsupported overlapping replacements give `unknown`.

The dedicated circle solver requires positive fixed dimensions, default aspect ratio, unique IDs, numeric coordinates and constant radii. It accepts static translations, quarter turns and uniform scales on the circle or enclosing groups. Coordinates, radii and distances default to SVG user units. For center errors and disk gaps, `px(e)` on either side of a comparison uses CSS pixels after uniform scaling. Put arithmetic inside `px(…)`. Moving centers use linear `cx` or `cy` keyframes from time zero, repeating indefinitely. This solver requires a shared clock. Shifted center tracks use general interval bounds instead.

Each cycle covers `[0,T)`. At `T` the animation returns to its first keyframe. The checker computes exact bounds on squared relative distance along each segment. Contact only in the left limit at `T` satisfies `@a ∩ @b = ∅`. A collision report gives a time within the cycle. Strokes, paint and visibility are outside these geometric claims. Unsupported structures, transforms, scripts, missing media and HTML players yield unknown for affected measurements.

## Endpoints and regions

Change the middle endpoint from `80 20` to `80 21` to reproduce a one-unit gap at 1 s. The two tracks are compared on their shared timeline. A script, stylesheet, ambiguous ID or external animation target can invalidate local reasoning. An unrelated title, background or filter definition can coexist with these claims. Simple class rules that set only supported paint properties leave geometry checks available. Paint checks that need the CSS cascade give `unknown`. The verifier indexes up to 64 MiB of serialized SVG and 262,144 indexed elements. Circle-only optimizations and baseline fields keep their stricter input profile.

```vela
!vela 0.8;
svg "0 0 100 60" {
  rect 2 2 96 56 id=frame fill=none stroke=black stroke-width=2;
  path "M10 20L60 20" id=tow stroke=blue {
    animate d values="M10 20L60 20;M10 20L80 20;M10 20L60 20" dur=2s repeatCount=indefinite;
  }
  g id=boat {
    animateTransform transform translate values="60 20;80 20;60 20" dur=2s repeatCount=indefinite;
    circle 0 0 4;
  }
}
!verify artifact {
  ∀ t ∈ [0,2) {
    @tow.start = [10,20];
    ‖@tow.end - @boat*[0,0]‖ ≤ .01;
    @boat ⊆ @frame;
    @frame.painted ⊆ svg.viewport;
  }
}
```

| Form | Interpretation |
|---|---|
| `@tow.start`, `@tow.end`, `@tow(2⁻).end` | Root coordinates of a line, polyline or single open path. Repeating linear or spline morphs require corresponding commands, including relative flags. Closed or compound paths give `unknown` |
| `@a`, `@a.painted` | Shape geometry or supported fill and stroke before clipping and occlusion. Groups and local `use` instances combine their children. Open contours denote the trace, closed contours include the interior |
| `@a.visible` | Paint contributing inside the viewport after user-space clips and later opaque layers. A translucent overlay preserves the underlying contribution |
| `svg.viewport` | Root rectangle including letterboxing for fixed `xMidYMid meet`. A viewBox alone gives the design rectangle. `px(e)` requires fixed dimensions |
| `P ∈ A`, `P ∉ A`, `A ⊆ B`, `A ⊂ B`, `B ⊇ A`, `B ⊃ A` | Point membership and inclusion. The strict forms exclude equality |
| `A ∩ B`, `A ∪ B`, `A ∖ B`, `Aᶜ` | Intersection, union, difference and complement in the plane. `svg.viewport ∖ A` restricts the complement to the frame |
| `dist(A,B)` | Infimum distance between nonempty regions or points. Removing a shared boundary can leave a zero gap. Boolean differences require fixed rectilinear contours |
| `area(A ∩ B)` | Area in squared user units. Two regions can meet along an edge even if this is zero |

The [cycling pelican](../tests/fixtures/verification/saltwind.vela) checks that the scarf stays in frame, the bill clears the passenger’s cap and the wing stays on the handlebar throughout the loop. These checks refer to the exported shapes, including motion between keyframes. A triangle without a stroke loses its fill when it collapses to a line. The checker solves for possible collinearity between linear keyframes and replays the claim at those times. A witness can report `time_exact` as a fraction such as `2/3`.

In [A Little Farther](../tests/fixtures/verification/tandem.vela), `∀ t ∈ [0,loop), @watch.painted ⊆ svg.viewport;` includes the captain’s gradient hat and its stroke. Local static `linearGradient` and `radialGradient` paints can inherit stops by local `href`. Stops with positive alpha throughout cover the shape. A fully transparent gradient contributes nothing. With mixed transparency the whole shape is an outer bound, sufficient to prove it stays inside the viewport. That bound alone cannot prove contact or overflow. A singular `gradientTransform` removes the affected fill or stroke. The witness names its definition and transform in `empty_paint`. Animated gradients and unresolved references can still yield `unknown`.

The passenger’s hat shows how to check occlusion. The red pompom covers part of the hat. A group inherits its ancestors’ clips. A `clipPath` inherits `visibility` and `clip-rule` from its definition tree and uses the referencing element’s coordinate system. Group opacity applies after its children are composed, so siblings inside a translucent group can still hide each other. A fully opaque gradient can hide earlier objects. A gradient crossing the opacity threshold gives only a bound. Masks, filters and unsupported clipping units can yield `unknown`.

```text
[1132,357] ∈ @cap(0).painted;
[1132,357] ∉ @cap(0).visible;
[1145,362] ∈ @cap(0).visible;
```

The checker follows lines, quadratic and cubic Béziers (`Q T C S`), multiple subpaths and repeating linear or spline morphs with matching commands and relative flags. It subdivides control hulls to bound separation and uses nonzero winding for supported point membership. Stroke and affine transform bounds can prove containment or clearance. Overlapping outer bounds alone never establish contact. For distance or contact at the same time, common translations and rotations can cancel. For a rotating anchor tracked by a linear segment, a second derivative bound limits the deviation between knots.

Exact cell decomposition for general Boolean comparisons needs fixed rectilinear contours. Moving regions can also use inner and outer bounds through intersections, unions, complements and differences. Area supports disks and fixed axis-aligned polygonal combinations. Elliptical arc regions, changing path topology, dashed strokes, animated paint, fonts or inconclusive bounds may yield `unknown`. Only a replayed in-domain instant can disprove an interval claim.

### Moving clips and repeating paint

[Trade Winds](../tests/fixtures/verification/tradewinds.vela) uses the same animated path for the scarf and its clip. The first condition below permits the stripes to disappear entirely. The second requires some stripe paint to remain visible at every instant.

```text
∀ t ∈ [0,T) {
  @stripes.visible ⊆ @scarf;
  @stripes.visible ≠ ∅;
  dist(@bill,@tuft) ≥ 8;
}
@body(0) ≈ @body(T⁻);
@nestling(0) ≈ @nestling(T⁻);
```

A matching closed contour, clock, interpolation and transform in a user-space clip can prove containment. The checker can establish nonemptiness by following a point on a real contour through the clip and past the opaque covers. Disjoint outer bounds can exclude a cover. Overlapping bounds alone leave the question open.

[Matinée à vélo](../tests/fixtures/verification/matinee.vela) checks `@shortBand ⊆ @shortRibbon` throughout 12 seconds. For sibling paths with matching clocks, key times, interpolation and transforms, the checker removes their shared displacement and bounds both contours over each segment. A nonzero winding and a boundary that misses the whole inner enclosure prove containment. Checking only the vertices or keyframes could miss a crossing.

For `@loaves.visible ⊆ @aboveBottom` the basket clip is smaller than the target. The clip is an upper bound on the visible paint, so proving its containment suffices. A named shape in `defs` has definition coordinates. A `userSpaceOnUse` clip uses the referencing element’s transforms. Removing this clip exposes a counterexample at 6 seconds.

A local static `pattern` may have transparent holes. Its host shape bounds `.painted` from outside. Pose comparisons can match the same tile with unchanged placement and, for object-relative units, unchanged geometry. An untransformed `userSpaceOnUse` tile with numeric dimensions also permits pure translations by whole tile periods. Animated resources and unresolved phase changes can yield `unknown`.

### Point membership and strokes

For a point in a group, a single child can establish membership even if another child has only an outer bound. Filled ellipses admit an inscribed quadrilateral, including under moving affine transforms. A point outside that quadrilateral can still return `unknown`. For a filled curve the winding test accounts for the stroke when ruling out contact. Visibility also checks the viewport, clips and later opaque layers.

A path consisting of one moveto and one circular arc (`M…A…` or relative commands) supports painted contact under translation. Use equal positive radii, endpoints at most a diameter apart, no fill and a solid round-capped stroke. The checker bounds the center and tests the angular sweep, the pen radius and both endpoints. A full disk can prove separation. Contact requires a point on the actual arc or its stroke. Unsupported shapes or inconclusive bounds can yield `unknown`.

### Reading a continuous proof

In [Tailwind](../tests/fixtures/verification/tailwind.vela), the pedals turn six times in eight seconds. The whole-scene interval `[0,T)` covers all six turns and the resets between them. An interval ending at the pedal period covers just the first turn.

```text
∀ t ∈ [0,T) {
  ‖@("starboard-crank")*[757,706] - @("starboard-sole")*[0,0]‖ ≤ .15;
  @skipper.painted ⊆ svg.viewport;
}
```

`check` summarizes proved motion on stderr. Each successful artifact claim can record up to 64 top-level time conditions in `interval_checks`. The block's `condition` index is zero-based. The interval solver combines only accepted subintervals. For fixed local anchor pairs, `bounds.lo` and `bounds.hi` enclose the distance throughout the interval. The displayed endpoints round outward. The upper bound of 0.111805 user units for the first pair is conservative. For painted containment, `margin_lower` gives guaranteed clearance from each edge, including strokes, when a bounding box is available. For a distance inequality, `margin_lower` gives a lower bound on the slack in the stated unit. A bound of zero still permits positive clearance.

For example, raising the bill clearance in Trade Winds to `21.6` produces a counterexample. `witness.time_exact` preserves fractional time. `comparison.violation_lower` bounds the shortfall from below. Where available, `comparison.closest` includes the distance enclosure and a candidate pair of contour points with segment indices, parameters and coordinate bounds in SVG user units. The pair need not realize the global minimum. Only a proved violation at an instant in the domain refutes an interval claim.

The same work checks `@blinking*[0,0] ∈ @blinking.visible` and `dist(@("port-sole").painted,@fender.painted) > 1`. The first follows a point through a blink. The second includes the toe and mudguard strokes. Reverting the toe control point from `Q64 -21` to `Q68 -21` and checking for disjoint paint gives a contact witness at 0.5 seconds.

## Loop seams

Even if a rectangle, circle or ellipse returns to the same position, its fill may have shifted along a gradient. For static linear gradients in `userSpaceOnUse`, the checker can compare colours at corresponding points. The witness’s `comparison` gives the gradient reference chain, positions, colour channel and values. Only a bound over the whole shape can establish equality.

The example compares the same group at the start and just before replay with `@drive(0) ≈ @drive(2⁻)`. Reading `@drive(2)` would see the reset frame. Each track uses its own clock for the left limit. If no element has ID `svg`, `@svg` selects the scene root.

| Claim | What it checks |
|---|---|
| `@a(0) ≈ @a(T⁻)` | Maximum corresponding point displacement and stroke width change each at most 0.15, and each premultiplied RGBA channel change at most 1/255 |
| `@a(0) = @a(T⁻)` | The same comparison with zero tolerance. Whole turns are equivalent |
| `‖@a(0)-@a(T⁻)‖ ≤ e` | Geometry alone, including transparent shapes, in root SVG user units |

The length unit for `≈` is CSS px with fixed width and height, otherwise root SVG user units. Explicit `px(e)` requires a fixed viewport. Optimization settings leave these limits unchanged. The report records times, units and tolerances in `state_checks`. On failure, `witness.comparison` identifies the first proven violation. Its difference can be smaller than the global maximum.

The checker reads the exported SVG, following ancestor transforms and descendants across basic shapes, corresponding path segments, local `use` and user-space `clipPath`. It handles linear and spline attribute keyframes and transforms repeating indefinitely. For quadratic and cubic Béziers, the control polygon bounds the displacement. Subdivision can expose an actual violating point. Appearance compares fill and stroke per shape with inherited styling and opacity, skipping shapes fully transparent at both times. Clip boundaries count as geometry. Occlusion and raster compositing are outside the proof. Unsupported effects, changing SVG path arcs or inconclusive bounds yield `unknown`.

[Express](../tests/fixtures/verification/express.vela) uses `calcMode=spline` for the head turn and a rotating `rect` with `rx=8` for each pedal. For each `keySplines` entry the checker brackets the cubic’s time coordinate with rational arithmetic, then bounds its progress. Rounded corners use exact rational quadratic arcs. An omitted radius follows the other axis before each radius is capped at half the corresponding side length. A failure points to an actual contour point. The square corner outside the arc can only help prove an upper bound.

This compares two instants only. Intermediate motion, velocity and audio continuity require separate checks.

### Composited viewport

`svg(0) = svg(T⁻)` checks exact final premultiplied RGBA throughout the viewport. `≈` allows 1/255 per channel. `@svg` compares corresponding objects. In this loop a different rectangle takes the same place on screen.

```vela
!vela 0.8;
svg "0 0 180 90" {
  g id=road {
    animateTransform transform translate from="0 0" to="-180 0" dur=1s repeatCount=indefinite;
    rect 50 30 40 40 fill=red;
    rect 230 30 40 40 fill=red;
  }
}
!verify artifact { svg(0) = svg(1⁻); }
```

Changing `230` to `290` gives a witness with coordinates, channel, both values and source layers. The checker first looks for identical animation inputs or identical visible layers after culling. Otherwise it partitions fixed axis-aligned solid fills at both times and evaluates source-over with exact arithmetic on each cell, edge and vertex. Group opacity applies once. This vector model excludes raster antialiasing. Unresolved curves, gradients, strokes and effects can return `unknown`.

For a translating group at the root, repeated `use` instances or nested groups can exchange places. The checker compares content, transforms and paint order, skipping copies proved outside the viewport. Whole periods of a local dash pattern preserve its phase. This covers the ten scrolling groups and the bicycle chain in [Matinée à vélo](../tests/fixtures/verification/matinee.vela).

The channel limit in `≈` gives no positional tolerance. In that scene, `171*TAU` and twice that step serialize with a discrepancy of `0.0000000000001`. The checker tests a point between the two displaced edges and reports the tile offset and both channel values if the final colours differ. Rounding the shared step once to 12 decimal places makes the serialized positions agree. Point tests can only refute a claim.

### Skew and dashed strokes

Static and animated `skewX` and `skewY` use the tangent of the angle for coordinates and its derivative for velocity. Angles at odd multiples of 90° and intervals crossing those poles yield `unknown`. For nonuniform scaling or skew, the checker bounds stroke width changes over all directions. An upper bound alone cannot refute a claim.

Appearance checks read inherited and local `stroke-dasharray` and `stroke-dashoffset` with numeric or `px` linear keyframes. Odd lists are doubled and repeating dash-gap pairs reduce to the fundamental pattern. An all-zero list or `none` gives a solid stroke. Both `≈` and `=` require the normalized pattern and phase to match. The offset below advances by 12 periods. Changing it to −119 produces a phase difference of 1. Geometry and velocity claims omit dash appearance.

```vela
!vela 0.8;
svg "0 0 120 60" width=120 height=60 {
  g id=silk {
    animateTransform transform skewX values="-22;-19;-22" dur=12s repeatCount=indefinite;
    path "M30 10 Q60 55 110 20" fill=none stroke=teal stroke-dasharray="1 9" {
      animate stroke-dashoffset from=0 to=-120 dur=12s repeatCount=indefinite;
    }
  }
}
!verify artifact { @svg(0) ≈ @svg(12⁻); }
```

When a node blocks a subtree proof, `diagnostic.blocked_element` identifies its location. Where available, `diagnostic.local_objects` lists up to three IDs in other branches for separate checks. They are candidates only. A local proof leaves the original claim `unknown`.

### Velocity continuity

Use `@drive′(0) = @drive′(2⁻)` to require matching velocity vectors at every corresponding geometric point. To allow a difference, write `‖@drive′(0)-@drive′(2⁻)‖ ≤ 5`. Bare bounds use root SVG units per second. With a fixed viewport, `px(5)` means five CSS pixels per second. Velocity has no default tolerance, so `≈` is unsupported. Check position and velocity separately. The rotating group above passes both checks after a full turn at constant angular speed.

Use the prime character `′` (U+2032). At a knot, `@a′(t)` takes the right velocity and `@a′(t⁻)` takes the left velocity. The checker differentiates the exported SVG segment by segment, dividing coordinate changes by the actual segment duration, preserving rotation winding and applying the product rule through ancestor transforms. Bézier velocities hold the path parameter fixed. Checks include transparent geometry and exclude rates of change of paint, opacity and audio. For spline timing the rate includes the factor `dy/dx` on the timing curve. At an endpoint with coincident controls, the first distinct control gives the one-sided tangent. At a corner radius clamp the two one-sided rates may differ. Discrete tracks, unbounded derivatives, unresolved paint interpolation or inconclusive bounds yield `unknown`.

In this reversal the endpoint positions agree, but velocities of +100 and −100 units per second differ by 200. Lower the last bound to 199 for a counterexample. For circles meeting the center measurement requirements above, `@piston′.center` also supports a speed bound over one full period, checked on every segment.

```vela
!vela 0.8;
svg "0 0 120 40" width=120 height=40 {
  circle 10 20 5 id=piston {
    animate cx values="10;110;10" dur=2s repeatCount=indefinite;
  }
}
!verify artifact {
  @piston(0) = @piston(2⁻);
  ∀ t ∈ [0,2), ‖@piston′.center‖ ≤ 100;
  ‖@piston′(0)-@piston′(2⁻)‖ ≤ 200;
}
```

## Motion and optimization

[Projection](../examples/verification/projection.vela) compares the encoded center against a perspective formula. The checker encloses both derivatives of smooth arithmetic, small nonnegative integer powers, sine and cosine. For interval length h and acceleration bound M, it adds Mh²/8 to the larger endpoint error. It subdivides inconclusive intervals. An unresolved singularity or branch yields unknown.

With `-O2` and an applicable SVG claim, the compiler tries fewer knots and shorter decimals. For sampled center tracks it can retain nonuniform knots based on interpolation error. It never replays callbacks and leaves explicit keyframes and keyTimes intact. It verifies the original, bounds the displacement between both decoded curves at the union of both sets of knots and rechecks the claims on the candidate. Convexity bounds displacement between knots. Only a smaller candidate within `--visual-error` (default 0.15 CSS px) and the declared limits is eligible. Otherwise the original is retained and its claims still apply. See `verification.optimization` for both sizes, hashes and the exact squared displacement bound.

## Checking and protecting edits

```bash
vela check examples/verification/ring.vela --param K=64 --json-errors
vela build examples/verification/projection.vela -O2 --manifest before.json
vela check examples/verification/projection.vela -O2 --baseline before.json
```

The first command deliberately fails. At radius 100, 64 segments deviate by about 0.12045 px. With 71 and 79 segments the deviations are about 0.09788 and 0.07906 px. Run `python3 tests/bench_verification.py` after building the release CLI to reproduce the comparison and time the projection builds.

`verification.claims` records the method, source, dependency hashes, proof steps and cache hits. Only proved family and artifact results can be reused from the local build cache. Instance checks run again. A baseline forces fresh proof checks. Use `--no-cache` on builds to bypass other incremental products too. The Rust checker and local cache are trusted. Reports support replay with the source and inputs, without a separate proof assistant.

A full baseline protects contracts, the audio schedule and delivered asset hashes. To allow selected changes, copy `verification.baseline`, retain `version` and `contracts`, and keep only the additional fields to protect. For example, keep `geometry` to permit paint changes, or keep selected IDs in `objects`. Both fields require the supported circle profile. Geometry ignores circle fill, stroke color and opacity. A mismatch or unavailable field raises `E_BASELINE`.

`E_VERIFY` reports a counterexample. Unsupported expressions, inconclusive bounds or exhausted budgets yield `W_VERIFY_UNKNOWN` in development and `E_VERIFY_UNKNOWN` with `check`, `build --release` or a baseline. Verification has no default step limit. An explicit `--max-verification-steps` applies independently to input validation, instance and family proofs together, optimization trials, and delivery checks. Input validation must succeed before execution. The checker also caps arithmetic size, enumeration, paths and subdivision depth. Python accepts `Compiler(source, params={"N": 24}, baseline=manifest, max_verification_steps=2000000).check()`.

For SVG object failures the terminal shows the relevant condition, time or interval and object locations where available. `--json-errors` retains the whole `claim` and, for a block, the failing `condition` with its source. Only counterexamples provide a `witness`.

When two unequal exact scalars display identically after rounding, `witness.comparison` retains distinct operands and the absolute `difference`. For `const T=8, cadence=T/6`, checking `T=6*cadence` compares 8 with 7.9999999999999998. The difference is 0.0000000000000002. Exact equality has no implicit tolerance.

For a position or velocity mismatch, `comparison.values` gives both root vectors at corresponding local points. A curve includes its segment and parameter. `comparison.error` bounds the magnitude of the difference. For example, `velocity [2.999, 0] vs [3.001, 0] user units/s · local [1, 2] · Δ 0.002 (limit 0)` disproves exact equality. When the enclosure crosses the tolerance, `diagnostic.kind = "numeric_precision"` preserves both intervals and leaves the result open.

For `unknown`, `diagnostic` includes the cause, step counts and optional limit. Continuous checks can add an unresolved interval, depth, motion costs and comparison bounds. Each enclosure has exact rational `lo` and `hi` endpoints and an outward-rounded `display`. If available, `diagnostic.sample` gives the most restrictive bound among the probed instants for the comparison. It does not establish an extremum or a violation.
