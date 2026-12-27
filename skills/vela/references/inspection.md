# VELA · Inspection

## Automatic inspection

```text
vela check --visual [--manifest <FILE>] [INPUT]
```

Offline Chromium (`vela-svg[render]`) samples up to 16 poses for layout, occlusion, flashes and jumps. `visual.risks` lists up to three findings. Samples never decide claims.

| `visual.coverage` | Automatic playback checks |
|---|---|
| `anchor_replay` | Browser matrices against proved local anchor distances, up to 961 seeks without screenshots |
| `jump_checks` | Suspected jumps localized and compared with adjacent motion |
| `seam` | Loop change, excess over adjacent motion and reset error |

A manifest file saves a failed `svg(t)` pair and `visual.difference`, or an object failure’s pose, available boxes and crop.

## Source lookup

```text
vela locate [--manifest <FILE>] [--id <ID>] [--path <N> ...] [INPUT]
vela locate --index <INDEX> [INPUT]
```

`INPUT` is SVG or stdin (`-`). Select by ID without `#` or preorder index (root 0). `--path` follows zero-based child indices. `--manifest` overrides the project map or adjacent JSON saved via `build -o <SVG> --manifest <JSON>`.

For `fill=$dots[0].color`, `fields.fill.path` identifies `dots[0].color`. Dynamic indices use loop values and arguments.

## Example · Compare two builds

Save this as `old.vela` and a copy with `fill=gold` as `new.vela`.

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

```sh
vela build old.vela --seed 42
vela build new.vela --seed 42
vela locate build/new.svg --id dot
```

## PNG preview and frame diff

Python snippets share a session. Browser rendering uses `vela-svg[render]` and Chromium. One time captures a pose, two compare poses (seconds). `region=(x,y,width,height)` limits analysis.

```python
from pathlib import Path
from vela import Compiler
from vela.preview import inspect_frames, compare_frames

calls = []
vm = Compiler(Path("new.vela").read_text(), observe={"cue": calls.append})
svg = vm.compile()
png, _ = inspect_frames(vm, svg, [1.1])
Path("pose.png").write_bytes(png)
diff, trace = inspect_frames(vm, svg, [1, 1.1], region=(0, 10, 80, 50))
Path("diff.png").write_bytes(diff)
for node in trace["nodes"]:
    if node["affected_pixels"]:
        print(node["line"], node["calls"])
```

### Macro observation

```python
cue, = calls
dot, = cue.nodes
assert float(dot.attributes["cx"]) == cue.args["x"]
assert dot.children[0].attributes["begin"] == "1s"
sound, = cue.sounds
assert sound.start_frame == sound.sample_rate
```

### SVG and PCM

```python
from xml.etree.ElementTree import fromstring
from vela.tools.svg_diff import compare_svg
from vela.tools.pcm_diff import compare_audio

a, b = (Path(f"build/{name}.svg").read_bytes() for name in ("old", "new"))
change, = compare_svg(fromstring(a), fromstring(b))["changes"]
assert change["attributes"] == {"fill": {"before": "teal", "after": "gold"}}
assert compare_audio(Path("build/old.wav"), Path("build/new.wav"))["equal"]
```

### Compare builds at sampled times

```python
frames = compare_frames(a, b, [0, 1, 1.1], size=(80, 60), region=(0, 10, 80, 50))
assert frames["samples_equal"], frames["frames"]
```

[Verification](verification.md) also covers intervals.
