# VELA · Verification

## Compile-time checks

```vela
!vela 0.8;
!params (N: ℕ[3,100]=12, R: ℝ[2,10]=5) where { R < N*2; }
const r: ℝ(0,2] = R/(2*N);
svg {circle 0 0 $r;}
!verify {0 < r < R;}
!verify ideal {N ≥ 10 → r ≤ R/20;}
```

Run `vela check scene.vela --param N=24 --manifest checks.json`. Inspect `verification.claims`. Keep the requested limits intact when fixing a counterexample. `unknown` means the compiler could not establish the claim.

Use `!verify` for current scalars, `audio.eventCount`, `event(i).track`, `event(i).startFrame` and `mix.preClipPeak`. Use `!verify ideal` for pure arithmetic across bounded inputs and `!verify artifact` for decoded WAV, SVG circles or local anchors. Inside checks, `=` compares, `^` raises to a power and `∀ i:Fin(N)` covers indices 0 through N−1. Ordinary expressions keep their JS meaning.

`!verify artifact {∀ t ∈ [0,2], ‖svg.point("arm",t)-svg.point("pin",t,25,0)‖ ≤ .1;}` compares local anchors in root SVG units. Use seconds for repeating linear transforms. For a failing time, inspect the animation via `vela locate build/scene.svg --id drive --path 0` or seek a standalone SVG in a browser with `document.documentElement.pauseAnimations(); document.documentElement.setCurrentTime(0.075);`.

## Comparing builds

Build `old.vela` and `new.vela` (teal → gold). Reuse the same `--seed`.

```vela
!vela 0.8;
macro cue(x){
  circle $x 30 6 id=dot { animate r from=6 to=12; }
  !sound 50ms $(s=>.1*Math.sin(2*Math.PI*440*s));
}
svg "0 0 80 60" {
  rect 0 0 80 10 fill=teal;
  !timeline begin=1s dur=200ms { cue(40); }
}
```

## Locate

`vela locate build/new.svg --id dot` traces fields, calls and loops. For `fill=$dots[0].color`, read `fields.fill.path` to find `dots[0].color`. For dynamic indices, inspect loops and arguments. Standalone builds need `-o new.svg --manifest new.json` for lookup.

Without a map, search source or observe macros.

```python
from pathlib import Path
from vela import Compiler

calls = []
vm = Compiler(Path("new.vela").read_text(encoding="utf-8"), observe={"cue": calls.append})
svg = vm.compile()
cue, = calls
dot, = cue.nodes
assert float(dot.attributes["cx"]) == cue.args["x"]
assert dot.children[0].attributes["begin"] == "1s"
sound, = cue.sounds
assert sound.start_frame == sound.sample_rate
```

## Compare

```python
from pathlib import Path
from xml.etree.ElementTree import fromstring
from vela.tools.svg_diff import compare_svg
from vela.tools.pcm_diff import compare_audio

a, b = (Path(f"build/{name}.svg").read_bytes() for name in ("old", "new"))
change, = compare_svg(fromstring(a), fromstring(b))["changes"]
assert change["attributes"] == {"fill": {"before": "teal", "after": "gold"}}
assert compare_audio(Path("build/old.wav"), Path("build/new.wav"))["equal"]
```

With `vela-svg[render]` and Chromium use seconds and (x, y, width, height) regions.

```python
from vela.preview import compare_frames, inspect_frames

frames = compare_frames(a, b, [0, 1, 1.1], size=(80, 60), region=(0, 10, 80, 50))
assert frames["samples_equal"], frames["frames"]
png, trace = inspect_frames(vm, svg, [1.1], region=(40, 30, 1, 1))
for node in trace["nodes"]:
    if node["affected_pixels"]:
        print(node["line"], node["calls"])
```

Put pure component checks in the library's `!verify ideal`. Fully annotated functions on bounded scalar domains then get result checks automatically. For fixed-viewport circles use `trajectoryError("dot",pos) ≤ px(.1)` in `!verify artifact` with a pure `pos(t)` returning two coordinates and t in seconds. With `-O2` inspect `verification.optimization`. To protect earlier results, rerun with the same flags and `--baseline checks.json`.
