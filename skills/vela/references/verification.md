# VELA · Verification

Copy `old.vela` to `new.vela`, changing only `teal` to `gold`.

```vela
!vela 0.6;
macro cue(){
  circle 40 30 6 id=dot { animate r from=6 to=12; }
  !sound 50ms $(s=>.1*Math.sin(2*Math.PI*440*s));
}
svg "0 0 80 60" {
  rect 0 0 80 10 fill=teal;
  !timeline begin=1s dur=200ms { cue(); }
}
```

## Compare outputs

Run `vela build old.vela` and `vela build new.vela`. Compare SVG structure and full WAV samples.

```python
from pathlib import Path
from xml.etree.ElementTree import fromstring
from vela.tools.svg_diff import compare_svg
from vela.tools.pcm_diff import compare_audio

a, b = (Path(f"build/{name}.svg").read_bytes() for name in ("old", "new"))
print(compare_svg(fromstring(a), fromstring(b))["changes"])
audio = compare_audio(Path("build/old.wav"), Path("build/new.wav"))
assert audio["equal"], audio
```

With `vela-svg[render]` and Chromium, sample below the strip. Times are seconds. Regions are `(x, y, width, height)` in pixels from the top left.

```python
from vela.preview import compare_frames

frames = compare_frames(a, b, [0, 1, 1.1], size=(80, 60), region=(0, 10, 80, 50))
assert frames["samples_equal"], frames["frames"]
```

## Trace a cue

`vela locate build/new.svg --id dot` traces the call chain. `observe` groups visuals and sounds by macro call.

```python
from pathlib import Path
from vela import Compiler

calls = []
vm = Compiler(Path("new.vela").read_text(encoding="utf-8"), observe={"cue": calls.append})
svg = vm.compile()
cue, = calls
dot, = cue.nodes
sound, = cue.sounds
assert dot.children[0].attributes["begin"] == "1s"
assert sound.start_frame == sound.sample_rate
```

Trace a pixel using the same compiler and SVG bytes.

```python
from vela.preview import inspect_frames

png, trace = inspect_frames(vm, svg, [1.1], region=(40, 30, 1, 1))
for node in trace["nodes"]:
    if node["affected_pixels"]:
        print(node["line"], node["calls"])
```
