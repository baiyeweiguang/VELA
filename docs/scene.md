# Native frames and shared revisions

**English** · [简体中文](scene_CN.md)

One VELA source supports builds, checks and frame queries. Save this as `wave.vela`.

```vela
vela! 0.9;
params!(amp:ℝ[0,70]=40);
duration! 3s;
const speed=state.speed??2;
const radius=viewport.width>=640?5:6;
svg! "0 0 320 180" {
  rect! 0 0 320 180 fill=#132943;
  for (let i=0; i<16; i++) {
    const y=90+amp*Math.sin(time*speed+i*.4);
    circle! $(10+i*20-camera.eye[0]) $y $radius fill=#ffbe55;
  }
}
```

```sh
vela check wave.vela
vela export wave.vela -o frame.png --start .75 --viewport 640,360
vela export wave.vela -o part.png --start .75 --viewport 640,360 --roi 128,64,256,128
vela export wave.vela -o pose.svg --start .75 --viewport 640,360
vela export wave.vela -o game.png --start .75 --state '{"speed":3}' --camera '{"eye":[4,0,10]}'
vela export wave.vela -o wave.mp4 --fps 30
```

`time` is the observation time in seconds. `duration! 3s;` sets the default playback length. Compile with `vela build wave.vela` to reuse `build/wave.vprog`. For SVG, supply `--start 0` for the first pose or omit time for native tracks with automatic sampling when needed. MP4 streams native frames evaluated at `start + i/fps` to FFmpeg.

Each observation fixes the following read-only inputs, including nested objects and arrays.

| Input | Meaning |
| --- | --- |
| `state` | A JSON object supplied by the host with `--state`, default `{}`. Here `speed` changes the wave speed. |
| `camera` | A JSON object supplied with `--camera`. Read `eye`, `target`, `up`, `near` and `far`. Explicit fields override the matching 3D camera settings. Here the eye's x coordinate shifts the dots. |
| `viewport.width`, `viewport.height` | Full viewport size in pixels. Set it with `--viewport width,height`. SVG exports also accept this input for expressions. |

`--roi x,y,width,height` crops PNG or MP4 in device pixels from the top left of the viewport. Crops retain the full camera and sample grid. SVG always covers the whole scene. Raw frames are packed premultiplied sRGB RGBA8. PNG uses straight alpha.

Native rendering supports shapes, paths, transforms, gradients, text, embedded bitmaps, patterns, markers, clips, masks, filters, static CSS and common SVG animation tracks. Text depends on host fonts. Filters and images may require rendering the full viewport before cropping. Scripts, external resources, `foreignObject` and CSS animations are outside native frame support.

## Python revisions

```python
from pathlib import Path
from vela import Compiler

source = Path("wave.vela").read_text(encoding="utf-8")
a = Compiler(source).compile(target="program")
b = a.revise(source.replace("#ffbe55", "#77ddff"))
view = dict(viewport=(640, 360), roi=(128, 64, 256, 128), at=(3, 4))
old, _ = a.evaluate("frame", **view)
png, info = b.evaluate("png", bindings={"amp": 32}, state={"speed": 3},
                       camera={"eye": [4, 0, 10]}, **view)
Path("part-b.png").write_bytes(png)
print(b.compile_stats, info["stats"])
```

`Compiler(source).compile()` produces SVG bytes. Request a program to retain the compiled instructions across observations. Pass in-memory imports with `modules={"lib.vela": text}`. A revision accepts numeric `params!` bindings. A replacement or a list of non-overlapping UTF-8 byte edits creates a new revision. The original stays usable. Independent threads can evaluate the same revision.

`compile_stats` records parsing and instruction reuse. Query statistics describe instantiation and rasterization. Eligible pure loops can skip entire ranges for a crop. When bounds are uncertain, the compiler evaluates the affected instances in source order.

### Check a pose or listen to a slice

```python
from vela import Compiler

rev = Compiler("""vela! 0.9; import {sample} from "std:audio"; svg! "0 0 64 64" {
  g! id=bike transform="translate(5 10)" { circle! $(time+2) 4 1 id=hub; }
  sound! $(sample(Array.from({length:2*sampleRate},(_,i)=>.2*Math.sin(440*2*Math.PI*i/sampleRate))));
}""").compile(target="program")
_, pose = rev.evaluate("inspect", at=1, object="bike.hub")
_, check = rev.evaluate("verify", at=1, object="bike.hub", expect={"center":[8,14]})
assert check["proved"], check["counterexample"]
wav, info = rev.evaluate("wav", at=(1, 4), duration=(1, 2))
```

A named observation reads Scene IR at one instant, without a pixel grid or SVG export. Use a qualified ID when names repeat. `origin` is the entry byte offset. `kind`, `transform` (world matrix) and `opacity` (local) describe the emitted node. Circles, ellipses and sharp rectangles also give a transformed `center` and geometric `bounds` as `[x,y,width,height]` before strokes, clips and occlusion. A solid `fill` gives straight RGBA8. An unpainted fill is `"none"`. Groups and paths have no implicit center. Resolved vector layers expose only ID, origin and kind. `expect` checks the supplied fields for exact numeric or string equality. Missing fields raise a diagnostic. Pixel checks and exported artifact contracts cover other properties.

## JSON Lines

Start `vela serve --stdio`. The host multiplexes UTF-8 JSON objects with unique string IDs. Wait for dependencies and correlate out-of-order responses by ID. The example assumes handles `r0`, `r1` and `b0`.

```jsonl
{"v":1,"id":"a","op":"open","entry":"main.vela","files":{"main.vela":"vela! 0.9; svg! \"0 0 64 64\" {rect! 0 0 64 64 fill=#112233;}"}}
{"v":1,"id":"b","op":"revise","base":"r0","patch":[{"path":"main.vela","replace":"vela! 0.9; svg! \"0 0 64 64\" {rect! $(state.x??0) 0 64 64 fill=#335577;}"}]}
{"v":1,"id":"c","op":"evaluate","rev":"r1","bindings":{},"query":{"kind":"frame","at":[0,1],"state":{"x":2},"viewport_px":[64,64],"roi_px":[8,8,16,16]}}
{"v":1,"id":"d","op":"read_blob","blob":"b0","offset":0,"length":1024}
{"v":1,"id":"e","op":"release","blob":"b0"}
{"v":1,"id":"f","op":"release","rev":"r1"}
{"v":1,"id":"g","op":"release","rev":"r0"}
```

- `frame` returns a handle to premultiplied pixels. `read_blob` returns up to 256 KiB per request in Base64. Release frames and revisions independently. Use `cancel` with `target` to remove a subscriber.
- `inspect` returns conservative candidates and their entry byte offsets. A candidate need not contribute a visible pixel.
- `verify` with `rgba:[51,85,119,255]` checks every pixel of this exact region and time. It returns the first counterexample on failure. Evidence includes the input digest and coverage. Run `vela check` for authored SVG contracts.
- Add `object:"bike.hub"` to `inspect`, or `object:"bike.hub", "expect":{"center":[8,14]}` to `verify`. A viewport may bind expressions. Omit `roi_px` and `rgba`.
- `export` with `format:"wav"` takes a rational `at` and positive `duration`, e.g. `[1,2]` for half a second. Audio uses the absolute sample clock. Overlapping ranges can share blocks.
- `export` takes `format:"png"` or `format:"svg"`. Pass optional `state` and `camera` objects in `query`. SVG accepts `viewport_px` and rejects `roi_px`.
- The service only reads its project file map. Use one instance per trust domain. The host owns permissions and source merging. Memory limits account for estimated working buffers and retained products.

See the [engineering notes](internals.md) for architecture and measurements.
