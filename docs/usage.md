# VELA compiler manual

**English** · [简体中文](usage_CN.md)

Use `check` to validate a program, `build` to save it, `run` to [execute a script](#scripts) and `export` to produce media. See [native frames and revisions](scene.md) for repeated observations with different times, states, cameras and viewports.

## Installation and first build

Install [stable Rust and Cargo](https://rustup.rs/), then run the following command at the repository root. MP4 export also requires FFmpeg on `PATH`.

```bash
cargo install --path crates/vela-cli --locked
```

To build locally, use `cargo build --release -p vela-cli --locked` and run `target/release/vela` (`vela.exe` on Windows). The CLI includes `std:io`, `std:3d`, `std:audio` and `std:image`.

For the [Python API](#python-api), run `python -m pip install .` with Python 3.10 or later. Pip uses maturin to build the same Rust compiler. To install without Rust, pass pip a compatible `vela-svg` wheel instead. Both `vela` and `python -m vela` invoke the same CLI in the Python environment.

Save this program as `dots.vela`. See the [language specification](spec.md) for syntax and SVG mapping.

```vela
vela! 0.9;
const points=[
  {id:"left",   x:10, r:4},
  {id:"middle", x:30, r:5},
  {id:"right",  x:50, r:6}
];
svg! "0 0 60 40" {
  for (const p of points) {
    circle! $p.x 20 $p.r id=$p.id fill=#197b92;
  }
}
```

```bash
vela check dots.vela --strict-refs --strict-svg
vela build dots.vela
vela export build/dots.vprog -o dots.png
vela export dots.vela
vela locate build/dots.svg --id middle
```

The first two commands validate the drawing and write `build/dots.vprog`. The next two export a PNG and the project's SVG. Change the middle circle's `x` to `32` and run `vela export dots.vela` again. `locate` shows the expression that supplied its coordinates.

A `.vprog` stores the compiled instructions, module graph and VELA sources with time and inputs unbound. It contains neither a sequence of rendered frames nor copies of external images or audio files. Rebuild after changing the VELA sources. Keep the external resources available and use `--module-root` to set their root when moving a program. Load only trusted programs.

`build` and `link` preserve [host function](spec.md#host-functions) declarations. Use the SDK for execution. The CLI never auto-loads host scripts or libraries. Rewrite old JavaScript imports and rebuild any packages that depend on them. A script-capable viewer executes `script!` inside `svg!`.

`vela! 0.9;` records the source version. All versions use the same language rules.

## Twin beacons

Run the [entry](../examples/beacon/main.vela) and [component](../examples/beacon/parts.vela) from the repository root with the full CLI. Each block collects two lights and a mesh in source order. The left cube uses `d3.scene`. On the right, the user element `beacon.scene` passes `children` to the same projector and schedules sound. `orbit:90*time` changes the view over time and `camera=$right` passes the current view. Both coordinate systems emit the same `pad` fragment.

```bash
vela check examples/beacon/main.vela --strict-refs --strict-svg
vela export examples/beacon/main.vela --start 0.5 -o beacon.svg
vela build --unit examples/beacon/main.vela -o main.vprog
vela build --unit examples/beacon/parts.vela -o parts.vprog
vela link main.vprog parts.vprog -o beacon.vprog
vela export beacon.vprog --no-imports -o beacon.wav
vela export beacon.vprog --no-imports --fps 24 -o beacon.mp4
```

`--start 0.5` selects a single SVG pose with a bright ring on the right. Linking resolves the two units by module name. This project needs only `beacon.vprog` for subsequent exports. The one-second stereo WAV contains a 4,800-frame pulse starting at sample frame 24,000 at 48 kHz. The last command requires FFmpeg and produces 24 video frames. The ring peaks at frame 12, counting from zero.

## Scripts

The [greeting script](../examples/greet/main.vela) calls a [local function](../examples/greet/messages.vela) through a namespace. Run these commands from the repository root with either CLI build. Both `run` commands print `Hello, Ada & Lin!` and exit with status 0.

```bash
vela run examples/greet/main.vela -- Ada Lin
vela build --unit examples/greet/main.vela -o greet.vprog
vela build --unit examples/greet/messages.vela -o messages.vprog
vela link greet.vprog messages.vprog -o hello.vprog
vela run hello.vprog -- Ada Lin
```

For scripts and static 2D SVG, build a smaller CLI with `cargo build --locked -p vela-cli --no-default-features`. Replace `vela` above with `target/debug/vela`. This build can compile and link Twin beacons. Audio, 3D projection and raster rendering are omitted and requesting them raises `E_UNSUPPORTED`. Use the full CLI to export the linked package.


Save this as `script.vela`. Each `run` below prints `one two` and exits with status 0.

```vela run
vela! 0.9;
import {println} from "std:io";
export function main(args){
  println(args.join(" "));
}
```

```bash
vela run script.vela -- one two
vela build script.vela -o script.vprog
vela run script.vprog -- one two
```

Use shell quoting for spaces or empty arguments, e.g. `-- "one two" "" --help`. VELA passes the strings after `--` unchanged in one array. With no arguments the array is empty. Return an integer from 0 through 255. Falling through, `return;` and `undefined` mean 0. Other results raise `E_TYPE`.

Use [library declarations](spec.md#112-initialization-and-calls) at file scope. Only `run` starts the entry file’s exported function `main`. A missing or invalid entry raises `E_MODULE` and a duplicate binding raises `E_NAME`. Dependencies initialize once before the entry. `check` validates and initializes the modules without starting the script. `build` and `link` save code without running it. Scripts need no canvas. `run` disables reads of image and audio files.

`println(value)` uses the usual text conversion and appends LF. It is available only during the call to `main`, including its helpers. Calling it during initialization or media export fails. `--max-output` counts UTF-8 bytes including LF. The CLI writes the buffered output after a valid return, even for nonzero status. A VM error discards it. A write or flush failure reports `E_STDOUT` on stderr and exits with status 1. Bytes already written may remain.

## Inputs and verification

```bash
vela check examples/verification/geometry.vela --param N=24
vela check examples/verification/ring.vela --manifest checks.json
vela export examples/verification/relay.vela -o relay.svg
vela export examples/verification/ring.vela --start .5 -o ring.png
```

The [rail example](../examples/verification/relay.vela) calls one macro in two groups. Each group owns a `lamp`, addressed as `@upper.lamp` and `@lower.lamp`. An `verify! artifact` block checks their separation throughout the exported two-second SVG and their horizontal positions at one second.

`--state '{"speed":3}'` and `--camera '{"eye":[4,0,10]}'` accept JSON objects. `state` and `camera` are read-only, including nested data. Read `eye`, `target`, `up`, `near` and `far` from `camera`. Explicit host values override the corresponding 3D camera settings.

Repeat `--param NAME=NUMBER` to set several inputs. In Python pass `params={"N":24}` to `Compiler`. The manifest’s `verification` section reports inputs, claims, verdicts and source positions. A counterexample stops compilation. Run `check` to verify all claims, including audio and WAV. See the [verification specification](verification.md).

Use `--baseline checks.json` to recheck a previous manifest with the same build options. `--max-verification-steps 2M` sets the independent budget per proof pass.

`check` reports counterexample times, object IDs and source locations for failed SVG claims when available. Use `--json-errors` for structured diagnostics.

## Multi-file projects

Compile the entry file. [Night Chimes](../examples/modules/main.vela) imports a [drawing macro](../examples/modules/chimes.vela) with `import { chime } from chimes;` and a [score](../examples/modules/music.vela) with `import { play as melody } from music;`. Both use the same note table.

`from music` is shorthand for `from "./music.vela"`. It resolves only in the importing file’s directory. Use a quoted relative path for other directories or hyphenated names, as in `from "../audio/wind-bell.vela"`. See [Modules](spec.md#11-modules).

The compiler can parse independent libraries concurrently. Use `--jobs 1` for serial compilation or `-j4` to allow up to four concurrent module compilations. The default uses up to eight available CPUs. Module initialization and diagnostics keep their source order.

```bash
vela check examples/modules/music.vela
vela check examples/modules/main.vela --strict-refs --strict-svg
vela export examples/modules/main.vela --start 1 -o chimes.png
```

The module root defaults to the directory containing the entry file. Use `--module-root .` to allow files across the current directory tree. The compiler resolves real paths and rejects symlinks that escape the root, absolute imports, network addresses and output collisions. File imports from stdin are disabled unless `--module-root` specifies a base for relative paths. `--no-imports` disables file imports and image reads.

Standard modules remain available with stdin, `--no-imports` or a Python call without `modules`. They consume no file count, import depth or dependency source bytes. Execution still consumes computation and allocation budgets.

[`std:image`](std-image.md) embeds PNG, JPEG and WebP. Importing `read` needs no file access. Calling it does.

The compiler checks imports from [`std:audio`](std-audio.md) and [`std:3d`](std-3d.md) across the entry and its dependencies during linking. File imports require at least one name.

`check` accepts library files with exports, validates dependencies and runs initialization. Check the entry to catch errors that require a macro call. `fmt` reads only the current file. `optimize` preserves imports, so keep relative paths valid for the compact entry.

The Python API disables file imports by default. Pass a `modules` mapping of project-relative paths to UTF-8 decoded text to `Compiler`, `compile_svg`, `compile_media`, `parse` or `optimize`. `filename` defaults to `main.vela`. Specifying a filename alone grants no disk access. Pass [`FileModules`](std-image.md#python) for disk access.

```python
from vela import compile_svg

files = {"lib/dots.vela": "vela! 0.9; export macro dot(x){ circle! $x 20 6; }"}
source = '''vela! 0.9;
import {dot} from "../lib/dots.vela";
svg! "0 0 80 40" { dot(20); dot(60); }
'''
svg = compile_svg(source, filename="art/main.vela", modules=files)
```

## Incremental builds

For file inputs, project outputs preserve the path relative to your working directory. For example, `vela export examples/beats.vela` writes `build/examples/beats.svg` and `build/examples/beats.wav`. An input outside the working directory receives a path hash in its output name.

| Invocation | Result |
| --- | --- |
| `build FILE` | Save a program under `build/`. Use `-o NAME.vprog` to choose a path, or `-o -` for stdout. |
| `export FILE` | Write the complete SVG and optional WAV under `build/`, with an element map and incremental data. |
| `export FILE --release` | Write final assets under `release/` with `-O2` by default. Keep intermediate data under `build/`. |
| `export FILE -o PATH` | Select the format by extension. Use `-o -` for SVG on stdout. |
| `build -` or `export -` | Read stdin. The default stdout format is a program for `build` and SVG for `export`. |

```bash
vela export examples/audio/beats.vela --stats
vela export examples/audio/beats.vela --release
vela clean
```

A project export reuses eligible computations, drawings, projections, MDCT decoding and audio blocks. `--stats` writes JSON counters to stderr. Use `--no-cache` to bypass cache reads and writes. The [element map](#svg-element-lookup) remains available. An explicit SVG export without `--start` can also read the project cache.

The cache tracks geometry separately from artwork inside a `plane` or UV-mapped `mesh`. Editing a texture can reuse the projection while preserving current source locations. Changes to the geometry, UV coordinates or texture `viewBox` invalidate it.

`clean` uses project records to remove intermediate data and unmodified outputs under `build/` and `release/`.

### Editing imported modules

Edit the imported file, then check the entry. In [Night Chimes](../examples/modules/main.vela), the drawing and sound share the same score.

```bash
vela check examples/modules/main.vela --manifest chimes.json
vela export examples/modules/main.vela --start 1 -o chimes.svg
```

The compiler rereads the entry and all direct and transitive VELA dependencies. It checks syntax, exports, cycles and directory boundaries. `from music` and `from "./music.vela"` identify one dependency. Changing only a library updates `project_sha256` while preserving `source_sha256` in the manifest. A link failure preserves the last successful outputs and cache.

When checking or exporting a scene, calls to `std:audio.read` and `std:image.read` run again. Incremental compilation skips reuse that could hide these calls. Downstream computations can still reuse results for unchanged data.

Reuse operates on individual results. Library functions and macros are rebound to the current source, with captured values and arguments checked. Equal upstream results can still yield downstream hits. Initializers with side effects or shared object identity run again. Editing a bell’s color allows audio reuse. Editing the shared score updates both motion and sound.

`--stats` reports reused library declarations in `module_const_hits`, macro expansions in `macro_hits`, 3D projections in `projection_hits` and waveform blocks in `pcm_hits`. The manifest’s `audio.cache_hits` counts only reuse inside the audio kernel during this run. An incremental PCM hit bypasses the kernel, so the counts can differ.

### Compiling one module at a time

Compile [Night Chimes](../examples/modules/main.vela) in any order. Each invocation reads one source file. Pass the entry unit first and each reachable library once.

```bash
vela build --unit examples/modules/main.vela -o main.vprog
vela build --unit examples/modules/chimes.vela -o chimes.vprog
vela build --unit examples/modules/music.vela -o music.vprog
vela link main.vprog chimes.vprog music.vprog -o app.vprog
vela export app.vprog --start 1 -o pose.svg
```

After changing the score, rebuild just `music.vprog` and repeat the link and export. The linker resolves compiled imports by the original project-relative filenames. For nested directories, pass the same `--module-root` to every build. Units support VELA and standard modules and require linking before playback. The linked program retains the sources for diagnostics and verification. Linking needs no source files, Node or network.

## Media export

The scene reads `time` in seconds. A top-level `duration! 4s;` declares its length. Use `timeline(time,{duration:1,loop:true}).progress` for a one-second repeating motion. A sound starts at its own `begin`, and the waveform reads seconds since that start. See [sound events](spec.md#10-sound-events) and [audio synthesis](std-audio.md).

| Output | Command |
| --- | --- |
| Current frame | `vela export examples/pelican.vela --start 3.5 -o pelican.png` |
| Vector snapshot, including at zero | `vela export examples/pelican.vela --start 0 -o pelican.svg` |
| Complete vector document | `vela export examples/beats.vela -o beats.svg` |
| Offline player with SVG and sound | `vela export examples/beats.vela -o beats.html` |
| Stereo PCM16 | `vela export examples/audio/chimes.vela -o bells.wav` |
| H.264 video, with AAC when audible | `vela export examples/audio/viaduct.vela --fps 30 -o train.mp4` |
| All project assets at a chosen prefix | `vela export examples/beats.vela --format assets -o out/beats` |

**Choosing a format.** Omit `--start` for a complete SVG. [Dial](../examples/dial.vela) loops native keyframes. [Three Beats](../examples/beats.vela) plays once. Complex motion automatically uses approximate vector tracks over the declared duration. Inspect `export.precision` (`exact`, `sampled`, `static`) and `export.sampled_intervals` in the manifest. HTML uses the same export but requires seekable timing and excludes clicks and scripts. SVG has no audio track and may report `W_AUDIO_OMITTED`. For `E_EXPORT_UNSUPPORTED`, select a snapshot or MP4.

**Selecting a range.** Use `--start` for absolute seconds and `--duration` for the length of a WAV, HTML or MP4 clip. Use `-o` for clips and snapshots. PNG defaults to time zero. MP4 renders frames in the native engine and uses FFmpeg for encoding. `--fps` takes an integer from 1 to 240 and defaults to 30. Specify `--duration` when there is no finite end.

Audio sampling follows the requested range. For example, `vela export examples/audio/chimes.vela --start .5 --duration .1 -o note.wav` mixes only the selected tenth of a second. Stateful filters and callbacks may need earlier samples to reconstruct their state. The manifest keeps the original event schedule. For a window, `audio.first_frame` is its absolute start, `sampled_frames` counts work including warm-up and `reused_frames` counts frames supplied by cache hits. Peak and clipping positions use absolute frame numbers.

**Selecting sound.** Repeat `--track ID` to select tracks 0–255. The default includes all tracks. `--sample-rate` accepts 48000 (default) or 44100 and sets `sampleRate`. `--clip error` rejects peaks outside the representable range. Use `--clip hard` for deliberate clipping.

## Compiling 3D graphics

Build geometry with [`std:3d`](std-3d.md) or ordinary 3D primitives. Set `orbit:45*time` in the camera record to turn the camera by 45° per second. Every transform, light and camera field describes the current pose. `--projection-digits 3` rounds projected coordinates at output while preserving full precision for depth and visibility.

### Inspecting 3D animation

```bash
vela build examples/orbit.vela -o orbit.vprog
vela export orbit.vprog --start 1.5 -o pose.svg
vela export orbit.vprog --start 1.5 --viewport 720,540 --roi 240,150,240,240 -o detail.png
vela export orbit.vprog --start 1 --duration 2 --fps 24 -o turn.mp4
```

`--viewport WIDTH,HEIGHT` sets the device dimensions for SVG, PNG and MP4. `--roi X,Y,WIDTH,HEIGHT` selects a pixel rectangle within the viewport for PNG or MP4. The source observes the full viewport. See [native frames and revisions](scene.md) to reuse one program for many observations.

## Numeric optimization

Numeric optimization is on by default, independently of SVG encoding. Use `--no-numeric` (`numeric=False` in Python) to compare with regular execution. The `std:audio` processors and MDCT remain available.

See `numeric` in the [manifest](#step-debugging-and-source-tracing) for acceleration counters.

## SVG encoding

`-O0` preserves the original paths. Both `-O1` and `-O2` compact projected paths and their paint attributes. The choice of a pose or a complete animation belongs to `export` and `--start`. Use `--manifest` to inspect `svg_optimization`.

## Reusing static 2D graphics

| Options | Output and compatibility |
| --- | --- |
| `-O1 --optimize-2d` or `-O2 --optimize-2d` | Default target `portable`. Reuse groups and paths through `<defs>` and `<use>` and share styles via `<style>`. |
| `-O2 --optimize-2d --svg-target chromium` | Also reuse layered paths. The renderer needs CSS `d: path(...)` and custom properties or some paths may disappear. |

Reuse requires fewer SVG bytes and no increase in gzip size at level 9. See `svg_optimization` in `--manifest` for counts and bytes saved.

Structural reuse skips documents with animation, scripts or existing style sheets. It also skips the whole document when `fill` or `stroke` uses `context-fill` or `context-stroke`, because adding `<use>` could change paint sources. Choose `-O0` for pages depending on external CSS or the original DOM structure.

## CLI and diagnostics

Use `vela COMMAND --help` to inspect the current flags. For shared sessions over JSON Lines see [`vela serve`](scene.md).

```bash
vela export examples/pelican.vela --start 3.5 -o pelican.svg --manifest pelican.json
vela check examples/filter.vela --strict-refs --strict-svg
vela check --steps examples/filter.vela --snapshot-dir snapshots
vela import-svg examples/filter.svg --fidelity exact -o filter.vela
vela fmt filter.vela --compact -o compact.vela

```

Commands that accept an optional input file read stdin when it is omitted. `fmt`, `optimize` and `import-svg` write to stdout by default. Only one output can use stdout. Write the manifest to a file when stdout carries SVG or the event stream from `check --steps`.

Each output file is replaced atomically. If a multi-file export fails, `written` lists completed files. A successful `check` emits no graphics. Duplicate IDs and unresolved local references produce warnings by default. `--strict-refs` makes them errors. See [IDs and local references](spec.md#32-ids-and-local-references).

`--strict-svg` checks paths, finite coordinates, point pairs, lengths, per-character positions, viewBox, transforms and filter matrices, including projected geometry. It cannot validate arbitrary CSS or scripts. Use `--strict-refs` for local references.

Diagnostics include a code, file, line, column, snippet and any available call chain and output node. `--json-errors` writes JSON Lines to stderr. Positions count Unicode code points. Lines and columns start at 1, offsets at 0.

For lines longer than 240 code points, `snippet_column` gives the first column of the excerpt. The error’s index within it is `column - snippet_column`. Call and import chains longer than 12 frames keep the first and last six. `calls_omitted` or `imports_omitted` gives the number of preceding frames (`after`) and the number skipped (`count`). Long names and messages may be shortened. `bindings_omitted` counts bindings omitted due to long names.

| Code | Checks |
| --- | --- |
| `E_VERSION`, `E_PARSE`, `E_UNSUPPORTED` | Version header, grammar or unsupported construct |
| `E_IMPORT`, `E_EXPORT`, `E_MODULE` | Import syntax, missing or invalid exports, library initialization or output restrictions |
| `E_IMPORT_PATH`, `E_IMPORT_DISABLED`, `E_IMPORT_NOT_FOUND` | Invalid path, disabled access, missing or unreadable file |
| `E_IMPORT_CYCLE` | Dependency cycle |
| `E_IMAGE_DISABLED`, `E_IMAGE_PATH`, `E_IMAGE_FORMAT` | Image read disabled, invalid or unreadable path, unsupported or malformed image |
| `E_NAME`, `E_UNINITIALIZED`, `E_TYPE` | Binding, initialization or type |
| `E_CONTROL_FLOW`, `E_MACRO_CONTEXT` | Jump scope, macro placement or return value |
| `E_SVG_VALUE`, `E_DUP_ATTR` | Invalid SVG value, positional conflict or colliding XML names |
| `E_SVG_PATH`, `E_SVG_ANIMATION` | Path data, animation values or interpolation constraints |
| `E_PROGRAM` | Invalid or incompatible program. Rebuild the source with the current compiler. |
| `E_DURATION`, `E_TIMELINE` | Invalid work duration or local clock |
| `E_SOUND_SYNTAX`, `E_AUDIO_CONTEXT` | Sound arguments or declaration context |
| `E_AUDIO_TIME` | Invalid sound duration, start or empty sample interval |
| `E_AUDIO_SAMPLE`, `E_AUDIO_CLIP` | Waveform, sample value, channel shape or mix peak |
| `E_EXPORT_TIME`, `E_EXPORT_UNSUPPORTED`, `E_EXPORT_IO` | Invalid range, unsupported output representation or write failure |
| `E_LOCATE` | Missing or stale source map, ambiguous ID or invalid element location |
| `E_NAMESPACE`, `E_XML`, `E_REFERENCE` | Prefix, XML validity or static reference |
| `E_3D` | Space block placement, camera parameters, indices, faces, transforms or projection |
| `E_BACKEND` | Internal rendering or encoding failure |
| `E_BUDGET` | Budget exceeded or compilation canceled |

Runtime `bindings` lists up to 12 visible numeric bindings such as loop indices and geometry parameters. Path `subpath` and `segment` start at 1, including moves. `coordinate` names the component and `value_offset` is its character offset within the path string.

Audio diagnostics use zero-based `track`, `event_index`, `sample_index`, `global_frame` and `channel` for the track, event, local sample, global audio frame and channel. `sample_time` is local seconds.

`mdct()` errors may include zero-based `mdct_group`, `mdct_frame` within the group, `mdct_absolute_frame` within the waveform and `mdct_bin`. The absolute spectral frame equals group start plus frame in group and is independent of the `sound!` start.

## SVG element lookup

```bash
vela export examples/filter.vela
vela locate build/examples/filter.svg --id shadow
vela locate build/examples/filter.svg --id shadow --path 2 1
vela locate build/examples/filter.svg --index 3

vela export examples/filter.vela -o filter.svg --manifest filter.json
vela locate filter.svg --id shadow
```

Run `locate` from the project root. For project builds under `build/` or `release/`, it finds the element map automatically. For a standalone SVG, save the manifest on export. `locate` looks for a sibling JSON file with the same stem, such as `filter.json`. An explicit `--manifest FILE` takes precedence over both.

`locate` reads the original SVG and source files, verifies SHA-256 hashes and returns one JSON object with `index`, `name`, optional `id`, `file`, `line`, `column`, `offset` and the macro call chain `calls`. It runs no scripts and requires no browser or recompilation.

For SVG exported from a `.vprog`, keep that program alongside the export. `locate` checks the program and embedded source hashes. The result includes `program` and uses module-relative filenames inside the archive. Use `--id upper.lamp` to select one instance in [Relay](../examples/verification/relay.vela).

- Start at the root, a unique `--id` (`id` or `xml:id` without `#`), or `--index N` in element preorder with the root at 0.
- Append `--path 2 1` to select `children[2].children[1]`. Only elements count. In the example this selects the second `feMergeNode`.
- On an animation element, `animation` summarizes the target attribute, transform type, timing and known keyframe count. Long `keyTimes` lists show only their count. Use `fields` to find the expression that supplied the values.
- Use the tree as compiled. Scripts can invalidate indices and paths by editing the DOM. Runtime-created nodes and whole-document `raw-svg!` have no element mapping.

With a playback time and pixel coordinates, [`inspect_frames`](#checking-compiled-output) can also trace candidate shapes back to the source.

When the manifest links an element to an authored primitive, `locate` includes the following details. Element and instance numbers apply only to this build.

| Field | Meaning |
| --- | --- |
| `instance` | One expansion of the source primitive. Several projected fragments can share this number. |
| `instances`, `callsite_instances` | Distinct expansions at this source location and the subset sharing the innermost macro call site. Counts precede 2D template sharing and include each expansion only once across projection fragments. |
| `calls[].emit` | Fragment emission site, separate from its construction call. |
| `calls[].args` | Parameter bindings at macro entry. |
| `loops[]` | Loop location, zero-based iteration `index`, initial `bindings` for that iteration and number of enclosing macro calls (`depth`). |
| `fields` | Source of each final header field in the primitive’s file. `kind` is `positional`, `named` or `spread`. Optional `value_offset` locates a separate value expression, `binding` names a direct variable reference, `path` describes a static property access and `overrides` counts earlier occurrences. |

For `$items[0].color`, `path` is `items[0].color`. For `...theme.panel`, each field from the spread points to `theme.panel`. Paths describe the read at this site and stop at the local variable. Only identifier keys and nonnegative safe integer literals qualify. Dynamic indices, calls, optional chains and paths over 96 characters omit `path`.

In [The Summit Line](../examples/summit.vela), one `rect` in `glazing` paints eight panes across two cars. Look up a pane to see `instances=8` and `callsite_instances=2`. Use the `number` argument of `gondola` to identify the car.

With 2D reuse enabled, a shared template in `defs` retains one representative origin. Look up a specific `use` element for that instance’s macro arguments and loop context.

Each macro or loop frame inspects its first 16 bindings and records only `null`, booleans, finite numbers and printable strings up to 96 characters. Names over 80 characters are omitted.

## Reproducible randomness

`Math.random()` uses the current seed. Save this program as `stars.vela`. Each star draws its position and brightness from the sequence.

```vela
vela! 0.9;
svg! "0 0 320 180" {
  rect! 0 0 320 180 fill=#112640;
  for (let i=0;i<60;i++) {
    const x=Math.random()*320,y=Math.random()*180;
    circle! $x $y 1 fill=white opacity=$(.2+.8*Math.random());
  }
}
```

```bash
vela export stars.vela -o stars.svg --manifest stars.json
vela export stars.vela --seed 42 -o stars-42.svg
vela check --steps stars.vela --seed 42 --snapshot-dir snapshots
```

The first command chooses a fresh seed on the first draw and records it in the `seed` field of `stars.json`. If compilation fails after a random draw, diagnostics report the seed. With `--json-errors`, read the `seed` field. Pass that value to `--seed` to replay the run. The last two commands share seed 42 for comparing outputs and snapshots. Use the same source, compiler version, environment and options.

`run`, `check`, `export` and `optimize` accept an integer `--seed` from 0 to 9007199254740991. `optimize` compares original and compact versions with the same seed and preserves random calls. Supply that seed again when compiling the optimized result. In Python, `Compiler`, `compile_media`, `compile_svg`, `parse` and `optimize` accept `seed`, as in `compile_svg(source, seed=42)`.

To select the sequence in source, put `seed! 42;` before sampling. It restarts the sequence at 42 from that point even if `--seed` differs. `seed!;` restores the initial seed. See [Random sequences](spec.md#54-random-sequences) and [Lake Light](../examples/reflection.vela).

## Step debugging and source tracing

`check --steps` writes one JSON object per line to stdout. Add `--snapshot-dir snapshots` to save the corresponding SVGs under `snapshots/`. This option requires `--steps`. Forward references remain in `pending` until their definitions appear.

`syntax` marks syntax validation, `computed` a completed computation statement, `node` a committed node or batch, `sound` a sampled sound, `reference_pending` an unresolved reference and `document` the completed document. Each event carries `pending`, the `active_seed` and its draw count `random_position`. Snapshots temporarily close open parents. Each macro call and each direct visual loop iteration commits as a unit. Snapshots exclude partial failed batches. Geometry arguments are checked during collection. Each `d3.scene!` commits in one batch after projection. The manifest maps generated nodes to source primitives and call chains.

For multi-file programs `syntax` follows linking. Each initialized library file emits a `module` event. Built-in libraries emit none. Node origins, sound events and call stacks use file-local `file`, `line`, `column` and `offset`. Diagnostic `imports` follows the chain from the entry that first loaded that file.

Use `--manifest FILE` to write JSON or `--manifest -` when stdout is free. `build` reports the source and saved program. Supply `--param`, `--seed`, `--state` or `--camera` to `check` or `export` when binding a scene. Native frame exports report the source, its hash, `export` and `stats`. The fields below apply to `check` and full media exports as relevant.

| Field | Meaning |
| --- | --- |
| `source_sha256`, `output_sha256`, `output_bytes` | Source and SVG hashes and SVG size in bytes |
| `sources`, `project_sha256` | VELA files in first-read order. The project hash also covers images read. `source_sha256` covers only the entry. |
| `audio_files` | Project WAV files read by `std:audio.read`, with hashes, sizes, sample rates, channels and frame counts. |
| `images` | Files read by `std:image` with hashes, sizes, formats and dimensions, when used |
| `audio` | Sample rate, channel count, `tracks`, `selected_tracks` (`null` for all), event origins and timing, peak, PCM byte count and hash. `optimized_events` and `cache_hits` count optimizations and reuse. For visual-only builds, `skipped_events` counts skipped events and `sample_calls` counts actual samples. Unsampled channel counts and unmixed peaks are `null`. |
| `wave_reuse` | Present when the compiler examines native waveforms for reuse. `events` counts examined events. `complete_hits` counts whole events (also in `audio.cache_hits`), `subgraph_hits` counts intermediate signals. `reused_frames` sums frames across hits, which may overlap. `peak_buffer_bytes` covers only intermediate samples, capped at 2 MiB per build. |
| `strict_svg` | Whether global SVG semantic checks are on |
| `timing`, `export` | For `export`, visual duration class, selected range, actual duration, output hashes and trimming or silence padding |
| `budget_used` | Steps, estimated allocation bytes, nodes, final SVG bytes, sound events, samples and mixed frames |
| `syntax`, `backend`, `serialization` | Declared source version, compiler identifier and serialization |
| `vm` | Execution engine and version |
| `backend3d` | 3D renderer and projection counters |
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
| `--max-modules` | 256 dependencies, excluding the entry |
| `--max-module-depth` | 64 imports on the longest path from the entry |
| `--max-source-bytes` | 33,554,432 bytes across VELA sources, each counted once |
| `--max-depth` | 256 calls, also the JSON container nesting limit |
| `--max-array` | 1,000,000 entries per array, object, Map, Set, arc-length index or expanded argument list |
| `--max-string` | 8,000,000 UTF-16 code units per string |
| `--max-nodes` | 100,000 nodes |
| `--max-output` | 33,554,432 SVG bytes |
| `--max-allocation` | `4096M` (4 GiB estimated cumulative allocation) |
| `--max-audio-events` | 100,000 sound events |
| `--max-audio-samples` | 28,800,000 waveform samples across all events |
| `--max-audio-frames` | 14,400,000 frames including silence |
| `--max-export-bytes` | 134,217,728 bytes per build or export, including any requested manifest. Automatic element maps are excluded. This limit also applies to each image. |

For configurable limits, `budget` reports the metric, count, limit and CLI option. For example, `{"metric":"nodes","used":101,"limit":100,"option":"--max-nodes"}` means node 101 triggered the limit. Counts include the rejected operation. A batch can overshoot by multiple items. Intermediate output before optimization also counts. Cancellation, host stack and system memory limits have no configurable counter.

The manifest reports `step_version` 2. Charges include statements, expressions, calls, parameter binding, loops, destructuring, collection traversal, array spread, sorting and batch work. Iterators, callbacks, macros, 3D vertices, faces, potential occluders, split fragments, animation sampling and output share the same counters. The allocation budget tracks estimated cumulative allocations. It does not measure peak memory. Platform math libraries may differ slightly on transcendental functions. Ctrl+C interrupts the CLI.

The [West Lake soundtrack](../examples/audio/west-lake.vela) has 128 sound events. Use `vela check examples/audio/west-lake.vela --max-allocation 30000M` to allow for the cumulative cost of millions of waveform samples.

## XML import and formatting

Importing a compiled SVG recovers the visual content only. Keep the original `.vela` to edit the 3D camera or soundtracks.

`import-svg` preserves element and attribute QNames, namespace declarations, attribute strings, child order, mixed text, explicit whitespace, comments, CDATA and processing instructions (PIs). It compiles and reparses output to verify structure, ignoring attribute order, quote choice, entity spelling and empty-element syntax. The XML declaration is separate from PIs. XML parsing normalizes line endings. Scripts that inspect raw bytes or attribute order may observe serialization differences.

For elements containing only ordinary text, `import-svg` chooses the shortest [raw text block](spec.md#23-text-escaping-and-special-nodes) delimiter that fits the content. `fmt` preserves the block verbatim, including comments and indentation inside it.

Structured import rejects DTDs. Use [whole-document mode](spec.md#1-execution-model) to preserve the source verbatim. It marks the document `opaque` and skips structural and reference checks. The formatter uses tokens recorded by the parser. It removes VELA source comments and preserves strings and explicit XML comments.

## Exact optimization

```bash
python -m pip install '.[optimize]'
python -m vela.tools.token_count
vela optimize examples/filter.vela --encoding o200k_base -o small.vela
vela export small.vela -o small.svg

```

`python -m vela.tools.token_count` downloads and verifies tokenizer data under `.cache/vela-tokenizers` in the working directory. Set `VELA_TOKENIZERS` to use another directory. Subsequent counting is offline. `optimize` compacts the source and checks the compiled result using the same seed. For programs with sound, it checks SVG and audio. Compare token counts over both complete sources with the same tokenizer.

## Python API

Import these functions from `vela`. `compile_media` returns `CompiledMedia`. The export functions share that evaluation and return an `ExportReport` with paths, byte counts, hashes and duration.

| Call | Result |
| --- | --- |
| `rev = Compiler(source).compile(target="program")` | [Reuse a compiled revision](scene.md). `rev.evaluate("png", at=.75, viewport=(640,360), state={"speed":3}, camera={"eye":[4,0,10]})` returns PNG bytes and query details. |
| `compile_svg(source)` | SVG bytes, skipping audio work when safe. Use `Compiler(source).compile(svg_only=True)` to retain access to the manifest. Passing `on_step` forces full evaluation. |
| `media = compile_media(source, audio=AudioOptions())` | Defaults to `sample_rate=48000, channels=2, clip="error", tracks=()`. `AudioOptions(tracks=(1, 2))` mixes only tracks 1 and 2. |
| `export_assets(media, path)` | Use `path` as the filename prefix. |
| `export_wav(media, path, start=0, duration=None)` | Write a WAV, optionally restricted to a time range. |
| `export_html(media, path, start=0, duration=None)` | Write offline HTML, optionally restricted to a time range. |

`media.svg` holds SVG bytes. `media.audio` is `None` or `AudioBuffer(sample_rate, channels, frames, pcm)`. `pcm` holds read-only interleaved left/right little-endian float32 bytes. `media.manifest` holds the compilation manifest. For arbitrary time expressions use `target="program"` and evaluate the requested frame.

The following `optimize` call requires the optional dependencies and tokenizer data from the previous section.

```python
from pathlib import Path
from vela import Compiler, Limits, VelaError, compile_svg, format_source, import_svg, optimize

source = import_svg(Path("examples/filter.svg").read_bytes())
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

Use `observe` to inspect a macro’s output. Compare its bound argument with the emitted geometry and audio schedule.

```python
from vela import Compiler

source = """vela! 0.9;
import {sample} from "std:audio";
macro cue(x,at) {
  circle! $x 20 6;
  sound! $(sample(Array.from({length:2400},(_,i)=>.2*Math.sin(2*Math.PI*440*i/48000)),48000)) begin=$at;
}
svg! "0 0 40 40" { cue(20,1); }"""

rows = []
Compiler(source, observe={"cue": rows.append}).compile()
row, = rows
circle, = row.nodes
sound, = row.sounds
assert float(circle.attributes["cx"]) == row.args["x"]
assert sound.start_frame == row.args["at"] * sound.sample_rate
```

Pass `observe=callback` for all macro calls and visual loop iterations. A mapping selects macros by their declared names and loops by the key `None`. A key such as `("lib.vela", "cue")` takes precedence over the name alone, even when imported under an alias. Loops inside functions are excluded. Each selected expansion delivers one read-only `vela.Expansion` when it commits, children first. A later error can still fail the compilation. Check the collected results only after `compile()` succeeds.

- `name` gives the macro name and `index` the zero-based loop iteration. The unused field is `None`. `id` is local to this compilation. The `args` mapping holds initial parameter or loop bindings under the [same scalar limits as `locate`](#svg-element-lookup). The `source` mapping gives the call site or loop’s `file`, `line`, `column` and `offset`. The `definition` mapping locates the declaration of a macro and is `None` for loops. `parent` gives the enclosing expansion’s context, if any.
- `nodes` is a tuple of emitted nodes before document-wide SVG optimization. Inspect each node’s `name`, `attributes` mapping, `children` tuple, text `value`, processing instruction `target` and `source`. During 3D geometry collection `nodes` is `None`. Expansions in 2D content inside a `plane` still return a tuple.
- `sounds` is a tuple of schedules with `source`, `track`, `index`, `start_frame`, `frames`, `sample_rate` and `sampled`. It contains no PCM. `sampled=False` means sampling was skipped. The waveform may still be audible in a media build. Parent results include descendant output, so avoid counting it twice.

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

vm = Compiler(Path("examples/beats.vela").read_text(encoding="utf-8"))
svg = vm.compile(svg_only=True)
png, trace = inspect_frames(vm, svg, [0.5], region=(75, 50, 1, 1))
for node in trace["nodes"]:
    if node["affected_pixels"]:
        print(node["name"], node["line"], node["calls"])
```

`inspect_frames` takes SVG bytes from the same compiler instance and returns a full PNG. The region is `(x, y, width, height)` in pixels from the top left. At 0.5 seconds the blue circle covers the marker at `(75, 50)`. Hiding the circle changes the pixel and gives `affected_pixels=1`.

Use `rev.evaluate("png", at=.5, viewport=(640,360))` for a native image at an arbitrary time. The optional browser probes above apply to exported SVG.

## Testing and reproduction

Run the Rust tests from the repository root. Install the [Python package](#installation-and-first-build) to run the Python suite.

```bash
cargo test --locked -p vela-stdlib -p vela-core -p vela-cli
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
echo '{"case_id":"filter","program":"../examples/filter.vela","svg":"../examples/filter.svg"}' > .cache/cases.jsonl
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
