# VELA compiler manual

**English** · [简体中文](usage_CN.md)

## Installation and first build

The standalone CLI needs Python only for optional MP4 export. From the repository root, install it with [stable Rust and Cargo](https://rustup.rs/).

```bash
cargo install --path crates/vela-cli --locked
```

To build locally, use `cargo build --release -p vela-cli --locked` and run `target/release/vela` (`vela.exe` on Windows). The CLI includes `std:3d`, `std:audio` and `std:image`.

For the [Python API](#python-api), run `python -m pip install .` with Python 3.10 or later. Pip uses maturin to build the same Rust compiler. To install without Rust, pass pip a compatible `vela-svg` wheel instead. Both `vela` and `python -m vela` invoke the same CLI in the Python environment.

Save this program as `dots.vela`. See the [language specification](spec.md) for syntax and SVG mapping.

```vela
!vela 0.8;
const points=[
  {id:"left",   x:10, r:4},
  {id:"middle", x:30, r:5},
  {id:"right",  x:50, r:6}
];
svg "0 0 60 40" {
  for (const p of points) {
    circle $p.x 20 $p.r id=$p.id fill=#197b92;
  }
}
```

```bash
vela build dots.vela --strict-refs --strict-svg
```

This checks local references and SVG values while writing `build/dots.svg`. Use `check` with the same flags for validation alone.

To move only the middle circle, change its `x` to `32` and rebuild. Run `vela locate build/dots.svg --id middle` to see which expression sets its center. The result gives `fields.cx.path` as `p.x` and the loop index as `1`.

`!vela 0.8;` declares the file version. The compiler applies the current language rules to all inputs. Use the original compiler to reproduce historical works, as older programs may be incompatible.

## Inputs and verification

```bash
vela check examples/verification/geometry.vela --param N=24
vela check examples/verification/ring.vela --manifest checks.json
vela check examples/pelican.vela --visual --manifest frames.json
vela export examples/verification/ring.vela --format assets -o ring
```

Repeat `--param NAME=NUMBER` for multiple inputs. In Python use `Compiler(source, params={"N": 24})`. The manifest's `verification` section reports inputs, claims, verdicts and source positions. A counterexample stops the build. An unknown result warns in development and fails `check` and `build --release`. SVG-only builds cannot check the mix or WAV. See the [verification specification](verification.md).

Use `--baseline checks.json` to recheck a previous manifest with the same build options. `--max-verification-steps 2M` sets the independent budget per proof pass.

`check` reports SVG failures with time and source locations where available. With `vela-svg[render]` and Chromium, `--visual` [samples layout and motion](verification.md#automatic-visual-inspection). Adding `--manifest <FILE>` saves available crops, including a targeted pose for a failed object check.

## Multi-file projects

Compile the entry file. [Night Chimes](../examples/modules/main.vela) imports a [drawing macro](../examples/modules/chimes.vela) with `import { chime } from chimes;` and a [score](../examples/modules/music.vela) with `import { play as melody } from music;`. Both use the same note table.

`from music` is shorthand for `from "./music.vela"`. It resolves only in the importing file’s directory. Use a quoted relative path for other directories or hyphenated names, as in `from "../audio/wind-bell.vela"`. See [Modules](spec.md#11-modules).

```bash
vela check examples/modules/music.vela
vela check examples/modules/main.vela --strict-refs --strict-svg
vela export examples/modules/main.vela -O1 -o chimes.html --manifest chimes.json
```

The module root defaults to the directory containing the entry file. Use `--module-root .` to allow files across the current directory tree. The compiler resolves real paths and rejects symlinks that escape the root, absolute imports, network addresses and output collisions. File imports from stdin are disabled unless `--module-root` specifies a base for relative paths. `--no-imports` disables file imports, JavaScript and npm imports, and image reads.

Standard modules remain available with stdin, `--no-imports` or a Python call without `modules`. They consume no file count, import depth or dependency source bytes. Execution still consumes computation and allocation budgets.

[`std:image`](std-image.md) embeds PNG, JPEG and WebP without Node.js. Importing `read` needs no file access. Calling it does.

`check`, `build` and `export` accept `--node /absolute/path/to/node` for [trusted JavaScript and npm functions](interop.md). This enables unsandboxed code execution during linking and evaluation. VELA never looks up or installs Node and starts it only for a JavaScript import.

The compiler checks imports from [`std:audio`](std-audio.md) and [`std:3d`](std-3d.md) across the entry and its dependencies during linking. File imports require at least one name.

`check` accepts library files with exports, validates dependencies and runs initialization. Check the entry to catch errors that require a macro call. `fmt` reads only the current file. `optimize` preserves imports, so keep relative paths valid for the compact entry. It cannot execute JavaScript imports.

The Python API disables file imports by default. Pass a `modules` mapping of project-relative paths to UTF-8 decoded text to `Compiler`, `compile_svg`, `compile_media`, `parse` or `optimize`. `filename` defaults to `main.vela`. Specifying a filename alone grants no disk access. Pass [`FileModules`](std-image.md#python) for disk access. To call JavaScript, also supply [`node=`](interop.md#python).

```python
from vela import compile_svg

files = {"lib/dots.vela": "!vela 0.8; export macro dot(x){ circle $x 20 6; }"}
source = '''!vela 0.8;
import {dot} from "../lib/dots.vela";
svg "0 0 80 40" { dot(20); dot(60); }
'''
svg = compile_svg(source, filename="art/main.vela", modules=files)
```

## Incremental builds

Choose the output by how you invoke `build`.

| Invocation | Result |
| --- | --- |
| `build FILE` | Build the project under `build/`. Write SVG and, for works with sound, WAV. |
| `build FILE -o PATH` | Write one SVG regardless of the filename extension. Use `-o -` for stdout. |
| `build` or `build -` | Read stdin and write SVG to stdout by default. Use `-o PATH` to save it. |

Explicit SVG output and stdin builds create no project directory. Use [`export`](#media-export) for other formats.

```bash
vela build examples/audio/beats.vela -O1 --stats
vela build examples/audio/beats.vela --release
vela build examples/audio/beats.vela -O1 --no-cache
vela clean
```

A project build preserves the entry’s path relative to the working directory. Here the outputs are `build/examples/audio/beats.svg` and `build/examples/audio/beats.wav`. The directory `build/examples/audio/beats/` holds intermediate data. A path digest distinguishes same-named entries outside the project.

| Option | Behavior |
| --- | --- |
| `--release` | Requires a file input and excludes `-o`. Write final assets to `release/` and retain intermediates in `build/`. Defaults to `-O2 --optimize-2d`. An explicit `-O` overrides the level. |
| `--no-cache` | Skip incremental reads and writes. This also disables cache reads with `build FILE -o PATH`. |
| `--stats` | Write JSON to stderr with hits and saves by category and bytes read and written. |

Project builds also save an [element map](#svg-element-lookup) in the entry’s intermediate directory, even with `--no-cache`. Normal builds write `build.map.json` and release builds write `release.map.json`.

Every build parses the source. It reuses functions, macros, loops, drawing fragments, 3D projections, MDCT decoding and audio blocks by input. State that cannot be replayed safely is recomputed. Fix random sequences with `!seed` or `--seed`. Initial builds and large changes can incur extra overhead.

When only the SVG artwork inside a `plane` or UV-mapped `mesh` changes, the compiler can reuse the projection and attach the current artwork with its source locations. Changes to the geometry, UV coordinates or texture `viewBox` invalidate the projection. Artwork still counts toward execution budgets and undergoes the usual validation.

`build FILE -o PATH` (including `-o -`) can read the entry’s existing cache, including results saved by `build --release`. It rechecks sources, dependencies and options and recomputes missing or invalid entries without creating or updating the cache. Run from the same project root and check `incremental` in the manifest for reuse statistics.

### Editing imported modules

Always build the entry file. For [Night Chimes](../examples/modules/main.vela), change the bell color in [chimes.vela](../examples/modules/chimes.vela) between two runs of the same command.

```bash
vela build examples/modules/main.vela -O1 --stats --manifest chimes.json
```

The compiler rereads the entry and all direct and transitive VELA dependencies. It checks syntax, exports, cycles and directory boundaries. `from music` and `from "./music.vela"` identify one dependency. Changing only a library updates `project_sha256` while preserving `source_sha256` in the manifest. A link failure preserves the last successful outputs and cache.

Calls to JavaScript, `std:audio.read` and `std:image.read` run again on each build. Incremental compilation skips reuse that could hide these calls. Downstream computations can still reuse results for unchanged data.

Reuse operates on individual results. Library functions and macros are rebound to the current source, with captured values and arguments checked. Equal upstream results can still yield downstream hits. Initializers with side effects or shared object identity run again. Editing a bell’s color allows audio reuse. Editing the shared score updates both motion and sound.

`--stats` reports reused library declarations in `module_const_hits`, macro expansions in `macro_hits`, 3D projections in `projection_hits` and waveform samples in `pcm_hits`. The manifest’s `audio.cache_hits` counts only reuse inside the audio kernel during this run. An incremental PCM hit bypasses the kernel, so the counts can differ.

`clean` uses records in `build/` to remove intermediate data and unmodified outputs in both directories. `export` always performs a full build.

## Media export

Pass a waveform directly to `!sound` or import oscillators, envelopes, filters and effects from [`std:audio`](std-audio.md). To migrate programs that used the global `noise` or `mdct`, add `import {noise,mdct} from "std:audio";` immediately after the version header in each file that uses them. Keep just the names you need. Calls stay the same.

The compiler evaluates eligible numeric callbacks with the audio processing chain. `--no-numeric` disables callback acceleration. Dense inverse MDCT uses [RustFFT](https://docs.rs/rustfft/).

Within a build, two `!sound` events can reuse the same deterministic `std:audio` waveform, including a shorter prefix. For example, `gain(w,.2)` and `pan(w,.6)` can share the samples of `w` even when the events start on different tracks or construct equivalent waveforms separately. Intermediate samples retain float64 precision. Reuse preserves event order, callback effects and logical sample and budget counts. `--no-numeric` disables this reuse.

For example, `gain(sine(440), s=>.3*Math.exp(-2.1*s))` evaluates the exponential at every sample. For straight-line scalar callbacks with numeric captures, the compiler can reuse one register buffer per callback for the entire sound event. Allocation estimates charge the plan and one call frame once, while execution steps still count every sample. The same logical charges apply with `--no-numeric`. If any callback in the graph could change captured state or needs a dynamic type or index check, the graph keeps ordinary per-call accounting.

For works containing [sound events](spec.md#10-sound-events), SVG-only builds (`-o` or stdin) report `W_AUDIO_OMITTED`. These builds omit mixing and skip sampling when it cannot affect the visuals. Use `check` to validate both audio and visuals. `export` requires `-o` and infers the format from the suffix unless you specify `--format assets|wav|html|mp4`.

| Command | Output |
| --- | --- |
| `vela export examples/beats.vela --format assets -o build/beats` | Full `build/beats.svg` and stereo PCM16 `build/beats.wav`. Silent works produce SVG only. |
| `vela export examples/beats.vela --duration 4 --fps 30 -o beats.mp4` | H.264 with stereo AAC when sound is present. |
| `vela export examples/beats.vela -o beats.wav` | A WAV ending at the last sound by default. Silent works require `--duration` to set the length of silence. |
| `vela export examples/beats.vela -O1 -o beats.html` | A self-contained offline player ending at the later of the visual and audio end times. Specify `--duration` for infinite or unknown durations. |
| `vela export examples/audio/chimes.vela -O1 -o build/chimes.html` | Chimes synthesized with `std:audio` and synchronized to motion with shared time marks. |
| `vela export examples/audio/viaduct.vela -O1 --duration 14 -o build/viaduct.html` | Twilight Viaduct, 14 seconds. |
| `vela export examples/audio/west-lake.vela -O1 --duration 24 --projection-digits 2 --max-steps 2000M --max-allocation 30000M -o build/west-lake.html` | Sunset over West Lake, 24 seconds |

For MP4, install `python -m pip install ".[video]"` and run `python -m playwright install chromium`. The CLI launches Python (`VELA_PYTHON` can select an interpreter), Playwright Chromium and FFmpeg from PATH or imageio-ffmpeg. Audio synthesis and mixing, including [recorded voice](std-audio.md#recorded-voice), run in Rust. The renderer applies the HTML player's resource restrictions. Video frames use the SVG viewport at `start+i/fps` before the end, padding odd dimensions to even pixels. Choose 1–240 integer fps (default 30), up to 72,000 frames. Set `--duration` for infinite, unknown or silent static scenes. The final video frame may extend past the audio by less than one frame. The manifest reports input and encoded dimensions and frame counts. Artifact claims cover SVG and WAV only.

- `--start` and `--duration` apply to WAV, HTML and MP4, in seconds. Start defaults to 0. The compiler rounds both endpoints on the original audio timeline, trimming or padding with silence. Full assets always start at 0 and preserve leading silence.
- Repeat `--track ID` to mix selected tracks (0–255). All tracks are included by default. Individual tracks keep the common origin and total duration. In `viaduct.vela`, track 0 is the sound of wheels on rails and track 1 is the whistle.
- `--sample-rate` accepts `48000` (default) or `44100`. Read it as `sampleRate` in source. `--clip error` (default) rejects final peaks above 1. `--clip hard` clamps to `[-1,1]`. The compiler accelerates pure numeric waveforms and reuses repeated samples by default.
- The player supports pause, seek, replay, mute, volume and looping. With audio, it positions SMIL and CSS animations using the browser’s audio output timestamps, falling back to the audio context clock. HTML excludes scripts, hyperlinks, interactive events, external resources, `foreignObject` and `!raw-svg`. Use `--format assets` for such works.

## Compiling 3D graphics

[3D primitives](spec.md#9-3d-space), `camera.project` and [lighting and material attributes](spec.md#94-mesh-visibility-and-lighting) work directly inside VELA. Import modeling functions such as `extrude` from [`std:3d`](std-3d.md).

This single-file example uses `std:3d` to extrude a profile with a hole. It outlines the outer rim, hole and side edges. Save it as `frame.vela`.

```vela
!vela 0.8;
import {extrude} from "std:3d";
const frame=extrude("M-2 -2H2V2H-2Z M-1 -1H1V1H-1Z",.6);
svg "0 0 320 240" {
  !space3d {
    !camera 4 3 7;
    !light 2 4 3;
    mesh ...frame fill=#4ab6b2 stroke=#174555;
  }
}
```

```bash
vela build frame.vela --no-imports -o frame.svg
```

The default `!space3d` camera looks at the origin from `(0,0,10)`, with a centered principal point and a vertical field of view of 60°. Use `!camera 4 3 8;` to change the viewpoint. Later blocks inherit the last camera and intrinsics. Reset both with `!camera; !intrinsic;`.

```bash
vela check examples/visibility.vela --strict-refs
vela build examples/visibility.vela -o visibility.svg
vela build examples/orbit.vela -o orbit.svg --manifest orbit.json
vela build examples/orbit.vela --projection-digits 3 -o orbit-small.svg
vela build examples/west-lake.vela --projection-digits 2 -o west-lake.svg
vela build examples/summit.vela --projection-digits 2 -O1 -o summit.svg
vela build examples/crane-lantern.vela --projection-digits 2 -O1 -o crane-lantern.svg
```

[`visibility.vela`](../examples/visibility.vela) draws a torus in orthographic projection. `mode=hidden` keeps only visible mesh lines. Switch to `mode=wireframe` to show all lines. [`orbit.svg`](../examples/orbit.svg) plays a precomputed camera orbit in the browser. For complex models, start with fewer faces and a lower `samples` count to check composition.

[Crane Lantern](../examples/crane-lantern.vela) uses `mesh` with `uv` coordinates to wrap the crane motif around the curved lantern. `clipId=silk` confines ribs and highlights to visible silk. In the [animation](../examples/crane-lantern.svg), the butterfly passes in front at 1.2 seconds and behind at 5.2 seconds.

After visibility testing the compiler automatically joins mesh edges and removes duplicate and collinear points. Use `stroke-linecap=round` for wireframe connections around corners. Antialiasing at joins may differ slightly from drawing each edge separately. Dashes retain each edge’s starting position.

Most 3D circles and ellipses can omit `segments`. Complete outlines can become native SVG circles or ellipses. Partially visible strokes and animation can use elliptical arcs. Set `segments=12` for a fixed polygonal look. See [Projecting circles and ellipses](spec.md#projecting-circles-and-ellipses) for overlapping filled faces and other cases.

`check`, `build` and `export` accept `--projection-digits N` from 0 to 6, default 6. In Python use `compile_svg(source, projection_digits=3)`. Rounding applies only to emitted 3D coordinates. Clipping and depth retain full precision. Ordinary 2D SVG, stroke widths and explicit keyframe times stay unchanged. Rounding can alter visible outlines and automatic switching times. Very short segments may coincide or disappear. Try 3 digits, retaining 6 for small `viewBox` ranges, fine lines or high zoom.

### Inspecting 3D animation

Save the [sign example](spec.md#95-timelines-and-3d-motion) as `sign.vela`. Check placement and lighting with a low `samples` count. For brief occlusions, specify `keyTimes` in `!timeline` or `!orbit`. In a four-second animation, `keyTimes=$([0,.48,.5,.52,1])` samples the endpoints and 1.92, 2 and 2.08 seconds. On `!timeline` these times also apply to 2D animation functions on the same timeline.

In diagnostics, `frame` is zero-based and `keyframe_time` is the normalized time within the cycle. Open `sign.svg` in a browser to inspect the animation.

```bash
vela build sign.vela --strict-svg --strict-refs -O1 -o sign.svg
```

Even at `-O0`, the compiler chooses interpolation per primitive and attempts to refine samples near occlusion changes. Refinement reuses evaluated poses without rerunning user functions. Increase `samples` or add `keyTimes` to check fast turns and brief crossings between samples.

To confine highlights, export a primitive’s [visible region](spec.md#visible-regions-and-clipid) as a clipping path. Use `plane` for perspective artwork on a flat surface and [a mesh with UVs](spec.md#98-mesh-textures) for a curved one. Lower `tolerance` improves precision at the cost of more triangles and nodes. Check a static mapping before increasing pose density.

## Numeric optimization

Numeric optimization is on by default, independently of SVG encoding. Use `--no-numeric` (`numeric=False` in Python) to compare with regular execution. The `std:audio` processors and MDCT remain available.

The renderer samples 3D frames in parallel. `--jobs N` (`jobs=N` in Python) limits workers to 1–64. Use `--jobs 1` for serial execution.

See `numeric` in the [manifest](#step-debugging-and-source-tracing) for acceleration counters.

## Compressing SVG animation

`check`, `build` and `export` accept `-O` to optimize SVG output. For reducing VELA source tokens see [Exact optimization](#exact-optimization).

```bash
vela build examples/west-lake.vela --projection-digits 2 -O1 -o lake-compact.svg
vela build examples/west-lake.vela --projection-digits 2 -O2 --visual-error 0.15 -o lake-smooth.svg --manifest lake.json
```

| Option | Use when | Output |
| --- | --- | --- |
| `-O0` (default) | Preserve SVG structure and attributes | Disable output optimization |
| `-O1` | Preserve sample coordinates and switch times | Choose short absolute, relative, horizontal or vertical path commands. Collapse consecutive repeats in generated discrete tracks, keep explicit schedules and both ends of linear pauses, and combine repeated styles. |
| `-O2` | Allow smooth motion between samples | Applies `-O1` and fits continuously moving vertices and anchors sampled at equal intervals. Explicit schedules, refinements and outline switches keep their timing. |

For discrete 3D mesh tracks, `-O2` also collapses consecutive identical contours. When all projected vertices share a displacement within the error bound, the compiler can translate a reused path with `animateTransform`. Changes in visibility update the contour at the original switch times. Tracks with repeated timestamps skip this optimization.

Under a fixed orthographic camera, adjacent mesh paths can share translations, rotations, uniform scaling and their combinations. VELA checks the projected motion and timing of the meshes at each sample. Different expressions can produce the same motion. For rotation and scale, the visible contour must follow the shared transform, and the difference between arcs and linearly interpolated paths must fit the error bound. The compiler keeps paint order and groups only when it saves space. Perspective, shear, individual IDs, paint servers and scaling of stroked outlines prevent grouping.

At `-O2`, adjacent mesh groups can also share the first transform of a compound animation. For example, three wheels can orbit together while spinning about their own centers. VELA checks the parent rotation or infers a circular orbit from the projected origin of each group. It keeps the original tracks if the timing, error bound or byte savings do not permit sharing.

By default only `!space3d` output is processed. `--visual-error` applies to `-O2` only. It must be positive and finite, default 0.15. Error is measured in path user units at original sample times after projection rounding. It gives no bound for intermediate frames, transformed screen pixels or antialiasing. Choose `-O1` to preserve discrete switching times.

`--optimize-2d` extends compact encoding to hand-written 2D polylines with absolute `M`, `L`, `Z` and implicit `L` coordinate pairs, up to six decimal places. A path may be static or have one evenly spaced linear `animate d` track with consistent structure. Curves, custom `keyTimes` and superimposed animations bypass this step.

In Python use `compile_svg(source, optimization=2, visual_error=0.15, optimize_2d=True)`. In `--manifest`, the `svg_optimization` section records settings, processed and fitted tracks, keyframe counts before and after, 2D paths and bytes saved on styles. Global processing finishes before the `document` event. Use the final snapshot as the output. Optimization consumes compilation budget.

## Reusing static 2D graphics

| Options | Output and compatibility |
| --- | --- |
| `-O1 --optimize-2d` or `-O2 --optimize-2d` | Default target `portable`. Reuse groups and paths through `<defs>` and `<use>` and share styles via `<style>`. |
| `-O2 --optimize-2d --svg-target chromium` | Also reuse layered paths. The renderer needs CSS `d: path(...)` and custom properties or some paths may disappear. |

Reuse requires fewer SVG bytes and no increase in gzip size at level 9. See `svg_optimization` in `--manifest` for counts and bytes saved.

Structural reuse skips documents with animation, scripts or existing style sheets. It also skips the whole document when `fill` or `stroke` uses `context-fill` or `context-stroke`, because adding `<use>` could change paint sources. Choose `-O0` for pages depending on external CSS or the original DOM structure.

## CLI and diagnostics

Use `check` to validate, `build` to produce SVG and optional WAV files, `export` to write media and `locate` to trace SVG elements to source. `fmt` formats source, `optimize` reduces token count, `import-svg` converts SVG to VELA and `clean` removes generated project files.

```bash
vela build examples/pelican.vela -o pelican.svg --manifest pelican.json
vela check examples/filter.vela --strict-refs --strict-svg
vela check --steps examples/filter.vela --snapshot-dir snapshots
vela import-svg examples/smil.svg --fidelity exact -o smil.vela
vela fmt smil.vela --compact -o compact.vela
```

Commands that accept an optional input file read stdin when it is omitted. `fmt`, `optimize` and `import-svg` write to stdout by default. Only one output can use stdout. Write the manifest to a file when stdout carries SVG or the event stream from `check --steps`.

Each output file is replaced atomically. If a multi-file export fails, `written` lists completed files. A successful `check` emits no graphics. Duplicate IDs and unresolved local references produce warnings by default. `--strict-refs` makes them errors. See [IDs and local references](spec.md#32-ids-and-local-references).

`--strict-svg` checks path commands and arguments, finite coordinates, point pairs, common lengths, per-character positions, viewBox, graphic, gradient and pattern transforms, filter matrix sizes, SMIL durations, values, times, splines and path compatibility for continuous interpolation. Checks run before node commit and include projected 3D output. Whole-document `!raw-svg` is unsupported. Static checking covers only part of SVG attribute semantics and does not fully parse CSS or scripts. `--strict-refs` controls local references separately. Ordinary strings pass through by default. Arrays, matrix objects and sampling functions trigger relevant checks automatically. Strict mode also warns about transform playback with ordinary `animate`. Use `animateTransform` or `transform=$(fn)` in a timeline.

Diagnostics include a code, file, line, column, snippet and any available call chain and output node. `--json-errors` writes JSON Lines to stderr. Positions count Unicode code points. Lines and columns start at 1, offsets at 0.

For lines longer than 240 code points, `snippet_column` gives the first column of the excerpt. The error’s index within it is `column - snippet_column`. Call and import chains longer than 12 frames keep the first and last six. `calls_omitted` or `imports_omitted` gives the number of preceding frames (`after`) and the number skipped (`count`). Long names and messages may be shortened. `bindings_omitted` counts bindings omitted due to long names.

| Code | Checks |
| --- | --- |
| `E_VERSION`, `E_PARSE`, `E_UNSUPPORTED` | Version header, grammar or unsupported construct |
| `E_IMPORT`, `E_EXPORT`, `E_MODULE` | Import syntax, missing or invalid exports, library initialization or output restrictions |
| `E_IMPORT_PATH`, `E_IMPORT_DISABLED`, `E_IMPORT_NOT_FOUND` | Invalid path, disabled access, missing or unreadable file |
| `E_IMPORT_CYCLE` | Dependency cycle |
| `E_NODE` | Node executable, module loading, argument or result conversion, JavaScript exception or timeout. JSON diagnostics may include `javascript_stack`. |
| `E_IMAGE_DISABLED`, `E_IMAGE_PATH`, `E_IMAGE_FORMAT` | Image read disabled, invalid or unreadable path, unsupported or malformed image |
| `E_NAME`, `E_UNINITIALIZED`, `E_TYPE` | Binding, initialization or type |
| `E_CONTROL_FLOW`, `E_MACRO_CONTEXT` | Jump scope, macro placement or return value |
| `E_SVG_VALUE`, `E_DUP_ATTR` | Invalid SVG value, positional conflict or colliding XML names |
| `E_SVG_PATH`, `E_SVG_ANIMATION` | Path data, animation values or interpolation constraints |
| `E_TIMELINE` | Timeline placement, arguments or sampling |
| `E_SOUND_SYNTAX`, `E_AUDIO_CONTEXT` | Sound arguments or declaration context |
| `E_AUDIO_TIME`, `E_AUDIO_TIMING` | Invalid time, zero samples or conflicting shared timeline settings |
| `E_AUDIO_SAMPLE`, `E_AUDIO_CLIP` | Waveform, sample value, channel shape or mix peak |
| `E_EXPORT_TIME`, `E_EXPORT_UNSUPPORTED`, `E_EXPORT_IO` | Invalid range, unsupported HTML content or write failure |
| `E_LOCATE` | Missing or stale source map, ambiguous ID or invalid element location |
| `E_NAMESPACE`, `E_XML`, `E_REFERENCE` | Prefix, XML validity or static reference |
| `E_3D` | Space block placement, camera parameters, indices, faces, transforms or projection |
| `E_BACKEND` | Internal rendering or encoding failure |
| `E_BUDGET` | Budget exceeded or compilation canceled |

Runtime `bindings` lists up to 12 visible numeric bindings such as loop indices and geometry parameters. Nonfinite numbers appear as strings. Animation failures may include `attribute`, zero-based `keyframe`, `keyframe_count` and normalized `keyframe_time` for a failed callback. Path `subpath` and `segment` start at 1, including moves. `coordinate` names the component and `value_offset` is its character offset within the path string. A 3D `frame` starts at 0.

Audio diagnostics use zero-based `track`, `event_index`, `sample_index`, `global_frame` and `channel` for the track, event, local sample, global audio frame and channel. `sample_time` is local seconds.

`mdct()` errors may include zero-based `mdct_group`, `mdct_frame` within the group, `mdct_absolute_frame` within the waveform and `mdct_bin`. The absolute spectral frame equals group start plus frame in group and is independent of the `!sound` start.

## SVG element lookup

```bash
vela build examples/filter.vela
vela locate build/examples/filter.svg --id shadow
vela locate build/examples/filter.svg --id shadow --path 2 1
vela locate build/examples/filter.svg --index 3

vela build examples/filter.vela -o filter.svg --manifest filter.json
vela locate filter.svg --id shadow
```

Run `locate` from the project root. For project builds under `build/` or `release/`, it finds the element map automatically. For a standalone SVG, save the manifest when building. `locate` looks for a sibling JSON file with the same stem, such as `filter.json`. An explicit `--manifest FILE` takes precedence over both.

`locate` reads the original SVG and source files, verifies SHA-256 hashes and returns one JSON object with `index`, `name`, optional `id`, `file`, `line`, `column`, `offset` and the macro call chain `calls`. It runs no scripts and requires no browser or recompilation.

- Start at the root, a unique `--id` (`id` or `xml:id` without `#`), or `--index N` in element preorder with the root at 0.
- Append `--path 2 1` to select `children[2].children[1]`. Only elements count. In the example this selects the second `feMergeNode`.
- On an animation element, `animation` summarizes the target attribute, transform type, timing and known keyframe count. Long `keyTimes` lists show only their count. Use `fields` to find the expression that supplied the values.
- Use the tree as compiled. Scripts can invalidate indices and paths by editing the DOM. Runtime-created nodes and whole-document `!raw-svg` have no element mapping.

With a playback time and pixel coordinates, [`inspect_frames`](#checking-compiled-output) can also trace candidate shapes back to the source.

When the manifest links an element to an authored primitive, `locate` includes the following details. Element and instance numbers apply only to this build.

| Field | Meaning |
| --- | --- |
| `instance` | One expansion of the source primitive. Several projected fragments can share this number. |
| `instances`, `callsite_instances` | Distinct expansions at this source location and the subset sharing the innermost macro call site. Counts precede 2D template sharing and include each expansion only once across projection fragments. |
| `calls[].args` | Parameter bindings at macro entry. |
| `loops[]` | Loop location, zero-based iteration `index`, initial `bindings` for that iteration and number of enclosing macro calls (`depth`). |
| `fields` | Source of each final header field in the primitive’s file. `kind` is `positional`, `named` or `spread`. Optional `value_offset` locates a separate value expression, `binding` names a direct variable reference, `path` describes a static property access and `overrides` counts earlier occurrences. |

For `$items[0].color`, `path` is `items[0].color`. For `...theme.panel`, each field from the spread points to `theme.panel`. Paths describe the read at this site and stop at the local variable. Only identifier keys and nonnegative safe integer literals qualify. Dynamic indices, calls, optional chains and paths over 96 characters omit `path`.

In [The Summit Line](../examples/summit.vela), one `rect` in `glazing` paints eight panes across two cars. Look up a pane to see `instances=8` and `callsite_instances=2`. Use the `number` argument of `gondola` to identify the car.

With 2D reuse enabled, a shared template in `defs` retains one representative origin. Look up a specific `use` element for that instance’s macro arguments and loop context.

Each macro or loop frame inspects its first 16 bindings and records only `null`, booleans, finite numbers and printable strings up to 96 characters. Names over 80 characters are omitted.

## Reproducible randomness

`Math.random()` runs at compile time. Save this program as `stars.vela`. The SVG stores each star’s position and twinkle period for playback in a browser.

```vela
!vela 0.8;
svg "0 0 320 180" {
  rect 0 0 320 180 fill=#112640;
  for (let i=0;i<60;i++) {
    const x=Math.random()*320,y=Math.random()*180;
    circle $x $y 1 fill=white {
      animate opacity values="0.2;1;0.2" dur=$((1+Math.random()*3)+"s") repeatCount=indefinite;
    }
  }
}
```

```bash
vela build stars.vela -o stars.svg --manifest stars.json
vela build stars.vela --seed 42 -o stars-42.svg
vela check --steps stars.vela --seed 42 --snapshot-dir snapshots
```

The first command chooses a seed and records it in the `seed` field of `stars.json`. If compilation fails after a random draw, diagnostics report the seed. With `--json-errors`, read the `seed` field. Pass that value to `--seed` to replay the run. The last two commands share seed 42 for comparing outputs and snapshots. Use the same source, compiler version, environment and options.

`check`, `build`, `export` and `optimize` accept an integer `--seed` from 0 to 9007199254740991. `optimize` compares original and compact versions with the same seed and preserves random calls. Supply that seed again when compiling the optimized result. In Python, `Compiler`, `compile_media`, `compile_svg`, `parse` and `optimize` accept `seed`, as in `compile_svg(source, seed=42)`.

To select the sequence in source, put `!seed 42;` before sampling. It restarts the sequence at 42 from that point even if `--seed` differs. `!seed;` restores the initial seed. See [Random sequences](spec.md#54-random-sequences) and [Lake Light](../examples/reflection.vela).

## Step debugging and source tracing

`check --steps` writes one JSON object per line to stdout. Add `--snapshot-dir snapshots` to save the corresponding SVGs under `snapshots/`. This option requires `--steps`. Forward references remain in `pending` until their definitions appear.

`syntax` marks syntax validation, `computed` a completed computation statement, `node` a committed node or batch, `sound` a sampled sound, `reference_pending` an unresolved reference and `document` the completed document. Each event carries `pending`, the `active_seed` and its draw count `random_position`. Snapshots temporarily close open parents. Each macro call and each direct visual loop iteration commits as a unit. Snapshots exclude partial failed batches. Geometry arguments are checked during collection. Each `!space3d` commits in one batch after projection. The manifest maps generated nodes to source primitives and call chains.

For multi-file programs `syntax` follows linking. Each initialized library file emits a `module` event. Built-in libraries emit none. Node origins, sound events and call stacks use file-local `file`, `line`, `column` and `offset`. Diagnostic `imports` follows the chain from the entry that first loaded that file.

When compiling VELA source, use `--manifest FILE` with `check`, `build` or `export` to write a JSON manifest. Use `--manifest -` when stdout is free.

| Field | Meaning |
| --- | --- |
| `source_sha256`, `output_sha256`, `output_bytes` | Source and SVG hashes and SVG size in bytes |
| `sources`, `project_sha256` | VELA files in first-read order. The project hash also covers images read and directly imported local JavaScript. `source_sha256` covers only the entry. |
| `audio_files` | Project WAV files read by `std:audio.read`, with hashes, sizes, sample rates, channels and frame counts. |
| `images`, `javascript` | Files read by `std:image` with hashes, sizes, formats and dimensions, and direct JavaScript imports. Present when used. The project hash cannot track arbitrary Node dependencies or I/O. |
| `audio` | Sample rate, channel count, `tracks`, `selected_tracks` (`null` for all), event origins and timing, peak, PCM byte count and hash. `optimized_events` and `cache_hits` count optimizations and reuse. For visual-only builds, `skipped_events` counts skipped events and `sample_calls` counts actual samples. Unsampled channel counts and unmixed peaks are `null`. |
| `wave_reuse` | Present when the compiler examines native waveforms for reuse. `events` counts examined events. `complete_hits` counts whole events (also in `audio.cache_hits`), `subgraph_hits` counts intermediate signals. `reused_frames` sums frames across hits, which may overlap. `peak_buffer_bytes` covers only intermediate samples, capped at 2 MiB per build. |
| `strict_svg` | Whether global SVG semantic checks are on |
| `timing`, `export` | For `export`, visual duration class, selected range, actual duration, output hashes and trimming or silence padding |
| `budget_used` | Steps, estimated allocation bytes, nodes, final SVG bytes, sound events, samples and mixed frames |
| `syntax`, `backend`, `serialization` | Declared source version, compiler identifier and serialization |
| `vm` | Execution engine and version |
| `backend3d` | 3D renderer and worker limit (`jobs`) |
| `projection_digits` | Maximum fractional digits for projected 3D coordinates |
| `limits`, `steps`, `step_version` | Limits, executed steps and counting rules version |
| `seed`, `random_algorithm`, `random_calls` | Initial seed, algorithm (`splitmix64-v1`) and total draws. `seed` is `null` when no seed or draws were requested. |
| `active_seed`, `random_position` | Final seed and draws since the last reset |
| `origins` | Node names, source offsets and call chains in preorder |
| `inspection` | `elements` maps element indices to `instances` or `null` where no source instance is available. Each instance’s `header` indexes the shared field maps in `headers`. Its `frame` points to a one-based `[parent, bindings]` row in `frames`, with 0 marking the end of a chain. |
| `incremental` | Reuse counters when an incremental cache is active |
| `pending`, `duplicates` | Unresolved references and duplicate IDs |
| `opaque`, `runtime_checked` | Whole-document pass-through and browser verification flags. `runtime_checked` is always `false` in a compile manifest. |

Inspect scripts and external references before opening an SVG from an unknown source.

## Execution budgets

Execution and verification count steps without a default step limit. Set `--max-steps` and `--max-verification-steps` when running untrusted programs. The manifest reports `limits.steps` as `null` when unset.

The following limits apply to `check`, `build` and `export`. Exceeding a budget raises `E_BUDGET`. `build` and `export` check the total output size, including files and stdout.

Append `M` to an integer for `--max-steps`, `--max-verification-steps` or `--max-allocation` to count steps in millions and allocation in MiB (1,048,576 bytes). Bare integers, Python `Limits` and JSON use steps and bytes.

| Option | Default limit |
| --- | ---: |
| `--max-steps` | Unlimited |
| `--max-modules` | 256 dependencies, excluding the entry. Each directly imported local JavaScript file counts once. Each npm specifier counts once per importing VELA file. |
| `--max-module-depth` | 64 imports on the longest path from the entry |
| `--max-source-bytes` | 33,554,432 bytes across VELA sources and directly imported local JavaScript files, each counted once |
| `--max-depth` | 256 calls, also the JSON container nesting limit |
| `--max-array` | 1,000,000 entries per array, object, Map, Set, arc-length index or expanded argument list |
| `--max-string` | 8,000,000 UTF-16 code units per string |
| `--max-nodes` | 100,000 nodes |
| `--max-output` | 33,554,432 SVG bytes |
| `--max-allocation` | `4096M` (4 GiB estimated cumulative allocation) |
| `--max-audio-events` | 100,000 sound events |
| `--max-audio-samples` | 28,800,000 waveform samples across all events |
| `--max-audio-frames` | 14,400,000 frames including silence |
| `--max-export-bytes` | 134,217,728 bytes per build or export, including any requested manifest. Automatic element maps are excluded. This limit also applies to each image and to binary data per Node.js message. |

For configurable limits, `budget` reports the metric, count, limit and CLI option. For example, `{"metric":"nodes","used":101,"limit":100,"option":"--max-nodes"}` means node 101 triggered the limit. Counts include the rejected operation. A batch can overshoot by multiple items. Intermediate output before optimization also counts. Cancellation, host stack and system memory limits have no configurable counter.

The manifest reports `step_version` 2. Charges include statements, expressions, calls, parameter binding, loops, destructuring, collection traversal, array spread, sorting and batch work. Iterators, callbacks, macros, 3D vertices, faces, potential occluders, split fragments, animation sampling and output share the same counters. The allocation budget tracks estimated cumulative allocations. It does not measure peak memory. Platform math libraries may differ slightly on transcendental functions. Ctrl+C interrupts the CLI.

## XML import and formatting

Importing a compiled SVG recovers the visual content only. Keep the original `.vela` to edit the 3D camera or soundtracks.

`import-svg` preserves element and attribute QNames, namespace declarations, attribute strings, child order, mixed text, explicit whitespace, comments, CDATA and processing instructions (PIs). It compiles and reparses output to verify structure, ignoring attribute order, quote choice, entity spelling and empty-element syntax. The XML declaration is separate from PIs. XML parsing normalizes line endings. Scripts that inspect raw bytes or attribute order may observe serialization differences.

For elements containing only ordinary text, `import-svg` chooses the shortest [raw text block](spec.md#23-text-escaping-and-special-nodes) delimiter that fits the content. `fmt` preserves the block verbatim, including comments and indentation inside it.

Structured import rejects DTDs. Use [whole-document mode](spec.md#1-execution-model) to preserve the source verbatim. It marks the document `opaque` and skips structural and reference checks. The formatter uses tokens recorded by the parser. It removes VELA source comments and preserves strings and explicit XML comments.

## Exact optimization

```bash
python -m pip install '.[optimize]'
python -m vela.tools.token_count
vela optimize examples/smil.vela --encoding o200k_base -o small.vela
vela build small.vela -o small.svg
```

`python -m vela.tools.token_count` downloads and verifies tokenizer data under `.cache/vela-tokenizers` in the working directory. Set `VELA_TOKENIZERS` to use another directory. Subsequent counting is offline. `optimize` compacts the source and checks the compiled result using the same seed. For programs with sound, it checks SVG and audio. Compare token counts over both complete sources with the same tokenizer.

## Python API

Import these functions from `vela`. `compile_media` returns `CompiledMedia`. The export functions share that evaluation and return an `ExportReport` with paths, byte counts, hashes and duration.

| Call | Result |
| --- | --- |
| `compile_svg(source)` | SVG bytes, skipping audio work when safe. Use `Compiler(source).compile(svg_only=True)` to retain access to the manifest. Passing `on_step` forces full evaluation. |
| `media = compile_media(source, audio=AudioOptions())` | Defaults to `sample_rate=48000, channels=2, clip="error", tracks=()`. `AudioOptions(tracks=(1, 2))` mixes only tracks 1 and 2. |
| `export_assets(media, path)` | Use `path` as the filename prefix. |
| `export_wav(media, path, start=0, duration=None)` | Write a WAV, optionally restricted to a time range. |
| `export_html(media, path, start=0, duration=None)` | Write offline HTML, optionally restricted to a time range. |

`media.svg` holds SVG bytes. `media.audio` is `None` or `AudioBuffer(sample_rate, channels, frames, pcm)`. `pcm` contains read-only interleaved left/right little-endian float32 bytes. `media.timing.kind` is `static`, `finite`, `indefinite` or `unknown`. `media.timing.end` gives the end time in seconds for finite animation. `media.manifest` holds the compile manifest.

The following `optimize` call requires the optional dependencies and tokenizer data from the previous section.

```python
from pathlib import Path
from vela import Compiler, Limits, VelaError, compile_svg, format_source, import_svg, optimize

source = import_svg(Path("examples/blink.svg").read_bytes())
compact = format_source(source, compact=True)
svg_bytes = compile_svg(compact, strict_refs=True, strict_svg=True)
short = optimize(compact, encoding="o200k_base")

vm = Compiler(short, limits=Limits(steps=100_000), cancel=lambda: False)
try:
    output = vm.compile()
    manifest = vm.manifest(output)
except VelaError as error:
    print(error.diagnostic(short, "short.vela"))
```

Create a fresh `Compiler` per compilation. `on_step(event, document)` runs synchronously with the current document. Save `serialize(document)` bytes inside the callback to retain snapshots. A truthy return from `cancel` stops execution. `Parser(source).parse()` returns the syntax tree. `parse(source)` returns the evaluated XML tree.

### Observing macro calls and loop iterations

With the source alone, use `observe` to check what one macro call produced. Here the animation and sound in `cue` both inherit the timeline’s start time of one second.

```python
from vela import Compiler

source = """!vela 0.8;
macro cue(x) {
  circle $x 20 6 { animate r values="6;12;6"; }
  !sound 50ms $(s=>.2*Math.sin(2*Math.PI*440*s));
}
svg "0 0 40 40" {
  !timeline begin=1s dur=200ms { cue(20); }
}"""
rows = []
Compiler(source, observe={"cue": rows.append}).compile()
row, = rows
circle, = row.nodes
sound, = row.sounds
assert float(circle.attributes["cx"]) == row.args["x"]
assert circle.children[0].attributes["begin"] == "1s"
assert sound.start_frame == sound.sample_rate
```

Pass `observe=callback` for all macro calls and visual loop iterations. A mapping selects macros by their declared names and loops by the key `None`. A key such as `("lib.vela", "cue")` takes precedence over the name alone, even when imported under an alias. Loops inside functions are excluded. Each selected expansion delivers one read-only `vela.Expansion` when it commits, children first. A later error can still fail the compilation. Check the collected results only after `compile()` succeeds.

- `name` gives the macro name and `index` the zero-based loop iteration. The unused field is `None`. `id` is local to this compilation. The `args` mapping holds initial parameter or loop bindings under the [same scalar limits as `locate`](#svg-element-lookup). The `source` mapping gives the call site or loop’s `file`, `line`, `column` and `offset`. The `definition` mapping locates the declaration of a macro and is `None` for loops. `parent` gives the enclosing expansion’s context, if any.
- `nodes` is a tuple of emitted nodes before document-wide SVG optimization. Inspect each node’s `name`, `attributes` mapping, `children` tuple, text `value`, processing instruction `target` and `source`. During 3D geometry collection `nodes` is `None`. Expansions in 2D content inside a `plane` still return a tuple.
- `sounds` is a tuple of schedules with `source`, `track`, `index`, `start_frame`, `frames`, `sample_rate` and `sampled`. It contains no PCM. `sampled=False` means sampling was skipped. The waveform may still be audible in a media build. Parent results include descendant output, so avoid counting it twice.
- `timeline` is the enclosing timeline at entry or `None`. It exposes `samples`, normalized `times` (a tuple or `None`) and the `defaults` mapping. Read the emitted nodes for actual animation attributes.

Observation preserves `svg_only` sampling rules, random draws and execution budgets. It adds no manifest fields and does not enable `--steps`. Incremental compilation skips fragment reuse that would hide expansions.

### Checking compiled output

Open the built SVG in a browser or [export synchronized HTML](#media-export). Scripts can check each output independently.

- For SVG structure, pass two root elements from `xml.etree.ElementTree` to `vela.tools.svg_diff.compare_svg`. Matches between anonymous nodes are hints.
- For audio, pass two WAV file paths as `pathlib.Path` objects to `vela.tools.pcm_diff.compare_audio`. It compares the format and the full integer PCM stream.

Neither check requires a browser. To trace pixels to source, run `python -m pip install ".[render]"` from the repository root. If system Chromium is unavailable, also run `python -m playwright install chromium`.

```python
from pathlib import Path
from vela import Compiler
from vela.preview import inspect_frames

vm = Compiler(Path("examples/smil.vela").read_text(encoding="utf-8"))
svg = vm.compile(svg_only=True)
png, trace = inspect_frames(vm, svg, [0.5], region=(52, 40, 1, 1))
for node in trace["nodes"]:
    if node["affected_pixels"]:
        print(node["name"], node["line"], node["calls"])
```

`inspect_frames` takes SVG bytes from the same compiler instance and returns a full PNG. The region is `(x, y, width, height)` in pixels from the top left. Here the blue rectangle is translucent at 0.5 seconds. Hiding either the rectangle or the background changes the pixel at `(52, 40)`, so both have `affected_pixels=1`.

Pass two times to compare two frames. To compare two SVG byte strings, use `vela.preview.compare_frames(left, right, [0, 0.5], size=(360, 220))`. Both functions disable document scripts and external resources. Pixel comparisons cover only the sampled times and region.

## Testing and reproduction

Run the Rust tests from the repository root. Install the [Python package](#installation-and-first-build) to run the Python suite.

```bash
cargo test --locked -p vela-core -p vela-cli
python -m unittest                                      # quick checks
python -m unittest tests.test_audio                      # one module
python -m unittest discover -k mdct                      # search all tests
VELA_TEST_SUITE=full python -m unittest discover -v      # full suite
```

For optional tokenizer and browser checks, prepare the dependencies before running the full suite. Local assets and render records live in `.cache/`.

```bash
python -m pip install '.[optimize,render]'
python -m vela.tools.token_count
python -m tests.render
```

The environment assignment above uses Bash. In PowerShell set `$env:VELA_TEST_SUITE="full"` before discovery and `Remove-Item Env:VELA_TEST_SUITE` to return to quick checks. Node.js provides reference results. `groupBy` requires Node.js 22 or later. Browser tests prefer system Chromium. You can also run `python -m playwright install chromium`. Missing Node.js or tokenizers cause relevant unit tests to skip. Rendering tests load reviewed examples and block external requests.

### Custom benchmarks

Run these developer tools from the repository root after preparing the [tokenizer data](#exact-optimization).

`python -m tests.bench repr` reads a local JSONL manifest with one case per line. Paths are relative to the manifest. Provide `program` for a hand-written source or omit it to measure an SVG import. This example keeps the manifest and results in `.cache/` under the repository root.

```bash
echo '{"case_id":"orbit","program":"../examples/orbit.vela","svg":"../examples/orbit.svg"}' > .cache/cases.jsonl
python -m tests.bench repr --manifest .cache/cases.jsonl --out .cache/repr.jsonl
```

To record per-frame evidence, set `VELA_RENDER_EVIDENCE=.cache/render.json` when running `python -m tests.render` and add `--render-evidence .cache/render.json` to `python -m tests.bench repr`. For Sunset over West Lake, Summit and Crane Lantern set `"projection_digits": 2` in the manifest to match their reference SVGs. Summit and Crane Lantern also need `"optimization": 1` for `-O1`.

`python -m tests.bench generate` takes a local model configuration and task manifest. Each task line contains `case_id`, `prompt` and an optional `images` array of paths. In the configuration, `rules`, `example` and `spec` are paths relative to the config file pointing to the [Model Guide](model-guide.md), an example of your choice and the [full specification](spec.md).

```json
{
  "encoding": "o200k_base",
  "conditions": ["SVG", "G0", "G1", "G2", "G3"],
  "rules": "../docs/model-guide.md",
  "example": "../examples/dial.vela",
  "spec": "../docs/spec.md",
  "model": "your-model",
  "settings": {"temperature": 0},
  "max_repairs": 1,
  "endpoint": "https://example.org/v1/chat/completions",
  "api_key_env": "VELA_API_KEY"
}
```

Save the configuration as `.cache/config.json` to inspect requests offline.

```bash
echo '{"case_id":"clock","prompt":"Draw a clock face with 60 tick marks."}' > .cache/tasks.jsonl
python -m tests.bench generate --config .cache/config.json --tasks .cache/tasks.jsonl --out .cache/dry-run.jsonl
```

SVG and G0 omit the guide. G1 uses the Model Guide, G2 adds an example and G3 uses only the full specification. To send real requests, set the model, endpoint and configured environment variable, then explicitly add `--live`. Both benchmarks start VELA compilations at seed 42. Model sampling parameters are configured separately.
