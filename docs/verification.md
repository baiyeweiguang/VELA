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

Use annotations on simple `const` and `let` bindings, named parameters and function results. They check initial values, reassignments, arguments and results that actually execute. The compiler does not track mutations through aliases of a vector. With an ideal block, annotated top-level scalar constants also generate family obligations. Their bounds never narrow the input domain. A proof about a function expression does not certify every execution path or every call.

## Reading a proposition

Use semicolons to separate claims. Comparisons chain. Inside checks `=` compares, `^` raises to an integer power from 0 to 32, and `%` gives the nonnegative residue for an integer and a positive modulus. Use `∧ ∨ ¬ → ↔`, `≠ ≤ ≥`, `π` and `‖v‖`. Ordinary VELA keeps its JavaScript-style operators.

`∀ i,j:Fin(N), i ≠ j → ...` ranges over every ordered pair of indices from 0 through N−1. `∃` asks for a witness. Combine groups as in `∀ i:Fin(N), t ∈ [0,T], ...`. Use fresh variable names. Real intervals use conservative closed bounds, so strict claims near open endpoints can remain unknown.

| Scope | What the checker uses |
|---|---|
| `!verify` | Final scalar bindings in the entry file, the event schedule and selected mix for this build |
| `!verify ideal` | All admissible inputs, pure scalar constants and simple named functions consisting of local constants and a return expression |
| `!verify artifact` | Scalar references and decoded SVG or stereo PCM16 WAV. `check` uses the in-memory assets. Export checks the requested files after encoding, before publication |

Calculations in checks use rational arithmetic. Observed numbers and input bounds use their shortest round-tripping decimal values. The ideal subset interprets source decimals mathematically. A proof in this model makes no guarantee about accumulated binary64 error, rounding in a browser, speaker latency or subjective quality.

The ideal checker enumerates small bounded integer domains, encloses real expressions with intervals and simplifies polynomial identities with guarded division. It recognizes vectors of the form `[R*cos(a),R*sin(a),0]` or their 2D equivalent. Equal phases modulo full turns give identical positions. For distinct equally spaced indices and nonnegative R, the shortest chord is at least 4R/N by concavity of sine. Unsupported code, unbounded dependencies, inconclusive bounds or budget exhaustion yield `unknown`. Testing individual inputs can refute a property but never establishes a universal claim.

## Measurements

| Expression | Meaning |
|---|---|
| `audio.eventCount`, `event(k).track`, `.startFrame`, `.frames` | Events in submission order, indexed from zero. Times are integer audio frame counts |
| `mix.preClipPeak`, `mix.clippedFrames`, `mix.frames` | Maximum absolute channel value before clamping, hard-clipped frames and total mixed frames |
| `wav.frames`, `wav.sampleRate`, `wav.duration`, `wav.peak` | Decoded frame count, rate, seconds and largest absolute PCM16 sample divided by 32768 |
| `frameError(t,fps)` | Distance in seconds to the nearest frame on a uniform display clock starting at zero |
| `radialError(id,R) ≤ px(e)` | Center distance from the SVG origin stays within R ± e for a whole cycle |
| `centerError(id,t,x,y) ≤ px(e)` | At time t in seconds the center lies within e of (x,y) |
| `separated(a,b,gap)` | Strict separation of two disks throughout a cycle, with an optional extra gap of zero by default |

SVG checks require a fixed unit-scale viewBox, direct circles with unique IDs, numeric coordinates and constant radii. A moving center uses uniform linear `cx` or `cy` keyframes beginning at zero, repeating indefinitely on a shared clock. The checker minimizes the squared length of the relative linear motion on each closed segment and checks its endpoints for maxima. The exact timestamp check wraps at the period. Strokes, paint and visibility are outside these geometric claims. Unsupported scene structure, transforms, scripts, missing media and HTML players yield unknown for the affected measurements.

## Running checks

```bash
vela check examples/verification/ring.vela --manifest checks.json
vela check examples/verification/ring.vela --param K=64 --json-errors
```

The second command deliberately fails. At radius 100 the inward deviation is about 0.12045 px with 64 segments, above the 0.1 px bound. With 71 segments it is about 0.09788 px. Inspect `verification.claims` in a successful manifest or `verification` in the JSON diagnostic for a failure.

`E_VERIFY` reports a counterexample. A development build records `W_VERIFY_UNKNOWN`. Both `vela check` and `vela build --release` require every declared claim to pass and report `E_VERIFY_UNKNOWN` otherwise. Use an assets export for joint SVG and WAV checks. In Python, `Compiler(source, params={"N": 24}).check()` uses the same strict checks.
