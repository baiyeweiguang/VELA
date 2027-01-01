# VELA 0.9 execution and rendering

[Language reference](spec.md) · [Usage](usage.md) · [中文使用手册](usage_CN.md)

The CLI, Python bindings and resident engine share `vela-core`. Source
becomes an immutable `Program`. Binding supplies parameters and host inputs.
Sampling produces Scene IR at a given time. A pixel request adds a viewport
and an optional device rectangle to produce Frame IR.

## From a revision to a frame

| Stage | What is shared | What can change independently |
|---|---|---|
| [Revision](../crates/vela-core/src/session/revision.rs) | Immutable UTF-8 files under project-relative names | Byte edits refer to a base revision and publish atomically. |
| [Frontend](../crates/vela-core/src/frontend/incremental.rs) | Statements whose text and parsing context still match | An editor can relocate spans and reparse a changed range. |
| [Program IR](../crates/vela-core/src/program/ir/lower.rs) | Decoded instructions, lexical plans and literals | The compiler relocates positions and relinks affected project inputs. |
| [Binding](../crates/vela-core/src/runtime/binding_state.rs) | Dependency facts and eligible typed draw kernels | Each execution owns its mutable state, resource limits and observations. |
| [Scene IR](../crates/vela-core/src/scene/ir.rs) | Ordered fragments with binary64 geometry, transforms and paints | A change to a material can preserve the geometry. A complete scene can serve multiple views. |
| [Frame IR](../crates/vela-core/src/render/raster/plan.rs) | Device bounds, ordered commands, isolated layers and retained coverage | A changed row invalidates its old and new coverage. |
| [Products](../crates/vela-core/src/session/query.rs) | Exact observations and their shared inputs | Frame, PNG and pixel verification can consume the same pixels. |

[Execution::prepare](../crates/vela-core/src/program/mod.rs) lowers and
[links](../crates/vela-core/src/program/modules.rs) the entry and imported
modules. [Dependency analysis](../crates/vela-core/src/program/stage.rs)
follows functions and control flow, records effects and checks dynamic
bounds. A static state lookup narrows observation inputs to the top-level
fields read. Indirect access can retain the whole object.

For source builds, `Options::jobs` bounds concurrent module parses and IR
lowerings per build, including the caller. Zero chooses the available CPU
count capped at eight. The resident engine uses its existing `Config::workers`
pool and caps any explicit setting at that width. The linker reads a bounded
window of large sibling sources on the caller, skipping cache hits. It can
claim queued work inline when workers are busy. Only the depth-first walk
assigns file numbers, charges budgets, reports errors and accepts results.
Initializers still run serially in dependency order. The job limit is absent
from revision digests and program archives.

A fresh `Execution` can call `run_program` with a shared `Program` and a
chosen `Output`. The runtime reinstates contracts and logical charges,
then [executes](../crates/vela-core/src/runtime/flow.rs) the linked
instructions. Closures capture the current lexical environment.
`Execution::compile` combines preparation and execution for a single
request. For repeated visual observations, `Output::scene(at)` yields a
[SceneProgram](../crates/vela-core/src/scene/mod.rs) with `instantiate`,
`frame` and `svg` methods.

### Standard library

[`vela-stdlib`](../crates/vela-stdlib/src/lib.rs) owns the standard module
exports and their numeric algorithms. The dependency runs from `vela-core`
to `vela-stdlib`. The [registry](../crates/vela-stdlib/src/binding/registry.rs)
keeps import names and signatures available even when the corresponding
evaluators are absent. The [shared values](../crates/vela-stdlib/src/value/mod.rs)
hold host-owned callback handles.

Build `cargo build --locked -p vela-cli --no-default-features` for scripts
and static SVG. The [decimal-grid encoder](../crates/vela-stdlib/src/vector/svg/encoding.rs)
works without a projector. A script build can link a media program for the
default host. Executing a missing provider reports `E_UNSUPPORTED`.
The `media` feature enables audio and 3D, `mdct` adds spectral processing,
and `scene` adds retained rendering. Default builds include all three.
The [greeting script](../examples/greet/main.vela) uses the same linker
and VM in either build. [Twin beacons](../examples/beacon/main.vela)
uses both host interfaces below. Linking checks the module names and
signatures. Executing its media requests needs the corresponding providers.

- [Geometry](../crates/vela-stdlib/src/space3d/primitives/mod.rs) builds editable records.
  The [scene collector](../crates/vela-stdlib/src/space3d/scene/mod.rs)
  shares one path for block directives and library-created fragments.
  It resolves the camera, lights, materials and occlusion before publishing
  ordered SVG nodes with optional numeric 2D geometry.
- [Audio](../crates/vela-stdlib/src/audio/schedule.rs) owns event timing,
  signal graphs, reader state, mixing and window selection. A
  [PCM source](../crates/vela-stdlib/src/audio/source.rs) is described by
  metadata and a frame reader. The host authorizes a recording and tracks
  its identity. The library adapts decoded WAV samples to the same reader
  as a sample table. It also validates the channel layout of reused blocks.
  [WAV and HTML output](../crates/vela-stdlib/src/audio/export.rs)
  consume the completed track. The CLI feeds video and the selected track to FFmpeg.
- [Image validation](../crates/vela-stdlib/src/vector/image.rs) operates on bytes.
  The runtime grants file access and attaches source locations to errors.
- [Number operations](../crates/vela-stdlib/src/math/number.rs) use the same function
  identifiers in the interpreter, register plans and packed draw operations.

The [host interface](../crates/vela-stdlib/src/binding/mod.rs) borrows the
caller's scope, evaluates arguments in order, charges budgets and commits
validated nodes with source positions. The evaluator retains control of
closures, numeric specialization, external reads, caching and cancellation.
A visual replay still evaluates event arguments. It skips registration and
sample generation for an already bound event. The media library has no
dependency on the VM or direct access to the filesystem.

### Incremental source edits

[Engine::open and Engine::revise](../crates/vela-core/src/session/mod.rs)
keep an editor [source cache](../crates/vela-core/src/frontend/cache.rs)
alongside the [linked project](../crates/vela-core/src/session/project.rs).
Paged units keep statement boundaries in Program IR and release their
parse trees. Source diagnostics use the current
revision's [character and byte positions](../crates/vela-core/src/program/ir/positions.rs).

[Program pages](../crates/vela-core/src/program/ir/pages.rs) group eligible
closed sibling draws in 64-row leaves. A local byte edit can rebuild a
single leaf and shift later positions. The [draw lowerer](../crates/vela-core/src/runtime/draw/incremental.rs)
folds constant pages into immutable scene columns and compares their values
with the previous revision. An edit to one row may therefore visit 64
rows at compile time, evaluate zero rows at sample time and update
one row in the renderer. Scope or token changes may require a wider parse.
Assembling and hashing the edited file still costs time proportional to its size.

### Numeric execution

The [register lowerer](../crates/vela-core/src/runtime/numeric/lower.rs)
handles numeric callbacks and counted loops. An ordinary first iteration
can establish step and allocation costs. Batching requires a compatible
scope, invariant costs and enough budget. The [draw compiler](../crates/vela-core/src/runtime/draw/mod.rs)
uses a [fold](../crates/vela-core/src/runtime/draw/fold.rs) for ordered
updates that only need a final value and a scan for draws that need each
prefix. Registers, prefix storage and cancellation belong to the request.

Independent iterations can map up to 64 rows per batch. The native
emitter processes the batch in groups of eight. Hot
[arithmetic expressions](../crates/vela-core/src/runtime/draw/specialize.rs)
share [operators](../crates/vela-core/src/runtime/numeric/map.rs) with the
portable evaluator. Sine and cosine of one input can share a
[range reduction](../crates/vela-stdlib/src/math/mod.rs). An invalid lane returns
to scalar execution to preserve diagnostic order and source location.

The [native backend](../crates/vela-core/src/runtime/numeric/loops/jit.rs)
uses dynasmrt on little-endian x86-64 and AArch64 Linux and macOS.
A bounded process-local cache shares generated code. Guards check the
numeric domains required by a kernel, including unsigned remainder.
Calls pin executable mappings. Code pages are written before becoming
executable. Unsupported instructions, targets or denied mappings leave
the portable evaluator available.

[Scene columns](../crates/vela-core/src/scene/columns.rs) store coordinates,
appearance and origins in immutable pages. A [map](../crates/vela-core/src/runtime/draw/eval/map.rs)
tracks reads separately for geometry and appearance, including which
conditional branches each row took. Changed inputs select rows to visit.
The evaluator records new reads even when the output stays equal. Only
changed values need to reach the renderer.

[Mixed scenes](../crates/vela-core/src/scene/regions.rs) keep independent
numeric loops in their authored positions among retained fragments.
The initial bind records output slots and logical costs. A time-dependent
sibling can replay its remaining instructions while successful numeric
regions keep their results. Guard failures, shared effects or global
styling can require wider evaluation. Sampling uses the linked program
throughout. `SceneNodes::visit_geometry` walks local draw coordinates in
paint order without flattening the fragments. Slice access can materialize
a contiguous node array.

## Programs and motion

`build` writes a trusted, versioned [.vprog archive](../crates/vela-core/src/program/archive.rs)
with linked instructions, relative module names and source text for
diagnostics. Its checksum detects corruption. `Execution::load_program`
validates the archive and restores positions and dependency facts without
parsing source or resolving imports. The host supplies bindings, limits,
and file access. Process-local identities and native
code stay out of the archive.

`time` addresses a scene in seconds. A waveform reads the absolute sample
instant and receives event-local time as an argument. The video writer
samples `start + i/fps` inside the clip. Audio sample boundaries are rounded
independently from the same absolute endpoints.

For a direct pure scalar callback the first sample establishes the call
cost and output shape. The [register plan](../crates/vela-core/src/runtime/numeric/samples.rs)
can then deliver a bounded column of numbers to the audio library in order.
The library rounds to Float32, validates the channels and retains the requested
frames. A failed sample consumes exactly its own call and the preceding calls.
Cancellation hooks, absolute-time reads and causal graphs keep ordered execution.
The verifier decodes the delivered WAV independently of the process record.

The [SVG exporter](../crates/vela-core/src/delivery/vector.rs) recognizes
direct numeric keyframes, simple linear motion and rotations when it can
account for the entire motion. `Output::scene(at).preserve_svg()` and
`Query::Svg` request an editable pose. [Scene lowering](../crates/vela-core/src/scene/lower.rs)
can preserve structured text, definitions, arc commands and authored
attribute precision. A pose samples the authored timeline at the requested
instant. Arbitrary playback uses the scene program or native frames encoded
by FFmpeg.

[Retained transforms](../crates/vela-core/src/scene/lower/retime.rs) can
sample a single-module scene when all clock reads feed numeric transforms
on independent, unnamed groups directly under the SVG root. The clock can
be `time` or the progress of a literal `timeline(time, options)`. Binding
records each emitted instance's scalar captures, paint index and any SVG
attribute span. A sample evaluates the original expressions, checks the
new matrices and their logical costs, and shares unchanged subtrees.
Other reads, observable effects, restricted budgets and failed guards
use ordinary evaluation. Edits and input bindings get their own plan.

For editable poses the initial binding validates the entire numeric
scene. If transform reuse is unavailable, a [snapshot check](../crates/vela-core/src/scene/lower/snapshot.rs)
can then recognize the same ordered document and revalidate local changes
to transforms, opacity and simple geometry. A match still runs the program,
checks references and output limits, and writes the current SVG. A miss
lowers the current document once. Numeric observations always request the
scene. The counters `svg_scene_skips` and `numeric_scene_builds` distinguish
validated snapshots from ordinary native lowering.

## Regional work

A cold crop can skip entire loop ranges. The [regional evaluator](../crates/vela-core/src/runtime/draw/eval/region.rs)
bounds geometry, stroke reach and antialiasing margins. It subdivides
inconclusive ranges and preserves paint order. Logical budgets include
skipped work. A possible error or limit violation can require ordinary
evaluation. A partial scene is reusable only for its viewport and covered
cells. A vector export needs a complete scene.

The [CPU rasterizer](../crates/vela-core/src/render/raster/mod.rs) produces
premultiplied sRGB RGBA8. Its global 256 × 256 device cells keep the camera,
subdivision, clipping and antialiasing phase stable across crops. A tiny
crop can require an entire cell. [Complex SVG layers](../crates/vela-core/src/scene/lower/vector.rs)
carry a resolved usvg tree with their transitive resources. Global CSS or
cross-tree animation can require a document-wide layer. resvg paints
without external resource lookup. Text uses system fonts. Filters and
images may require a bounded full-viewport surface before cropping.

The [retained frame plan](../crates/vela-core/src/render/raster/plan/pages.rs)
tracks ordered coverage for numeric runs and ordinary siblings in one
bounds hierarchy. Nonlocal compositing scopes stay together. Matching
views can refit changed branches and replay contributors in order.
Pixel-aligned solid rectangles allow exact damage. General geometry expands
damage to cells. Holding an earlier immutable frame can force a buffer
copy on the next change.

[Inspection](../crates/vela-core/src/render/raster/plan/spatial.rs) can
build a spatial index and return ordered candidates with their ancestor
groups. Its first traversal can visit the entire scene. A later pixel query
can still copy a matching retained surface. `Query::Verify` checks every
pixel at the requested time and rectangle and can report a counterexample.
[Artifact verification](../crates/vela-core/src/verify/artifact.rs) checks
delivered output separately.

## Reuse and scheduling

[Fragment reuse](../crates/vela-core/src/session/cache/mod.rs) checks
captured inputs and replays logical charges. [Retained draw caches](../crates/vela-core/src/scene/lower/ports.rs)
can share geometry, solid paints, transforms and placements separately.
Keys account for percentage bases and inherited styles. The current
traversal supplies offsets, scoped IDs and order. [3D projection](../crates/vela-stdlib/src/space3d/projection/output.rs)
passes numeric geometry directly to scene lowering and retains vector
attributes for delivery.

The [scheduler](../crates/vela-core/src/session/scheduler.rs) shares matching
binding, scene, pixel and product jobs on a bounded worker pool.
Subscribers cancel independently. Requests and leased blobs can outlive
a revision handle. `Engine::resident()` counts roots, weighted cache
entries, reservations, requests and jobs. Host and third-party allocations
can raise actual memory use. Isolate mutually untrusted clients externally.

WAV queries skip visual instantiation. [Audio reuse](../crates/vela-stdlib/src/audio/reuse.rs)
can restrict independent events to the requested interval. Stateful events
can need earlier samples. [Simulation histories](../crates/vela-core/src/scene/timeline.rs)
keep immutable event logs and prefix checkpoints. A correction can replay
only the affected suffix while earlier versions remain queryable.

### Reading the counters

| Counters | Work counted |
|---|---|
| `ir_page_rows_visited`, `draw_pages_lowered`, `constant_rows` | Rows visited in Program IR, pages lowered and rows folded at compile time |
| `scene_pages_reused` | Constant pages consumed at sample time, including those newly folded in this revision |
| `scene_nodes_evaluated`, `scene_nodes_skipped` | Logical numeric nodes evaluated or skipped during sampling, including groups |
| `region_ranges`, `region_ops` | Candidate index ranges and registers evaluated for regional bounds |
| `map_rows_visited`, `changed_rows`, `frame_rows_updated` | Rows selected for map evaluation, rows whose values changed or were first built and coverage rows updated |
| `numeric_regions`, `residual_replays`, `numeric_deopts` | Successful typed regions in mixed scenes, remaining instruction replays and guard fallbacks |
| `retimed_transforms` | Group transforms sampled from a retained binding without replaying the project |
| `math_kernel_runs`, `math_native_batches` | Successful arithmetic plan evaluations and batches run by generated map code |
| `requested_pixels`, `computed_pixels` | Output area and actual raster work, including partial updates and effect passes |
| `pixel_producers`, `pixel_hits`, `pixel_joined` | Pixel jobs started, cached results used and joins to in-flight jobs |

## Reproducing the checks

Run these checks from the workspace root. They do not require the optional
local benchmark suite.

```sh
cargo test --locked -p vela-stdlib
cargo test --locked -p vela-core --test linked --test demand --test replay
cargo test --locked -p vela-core --lib runtime::draw::eval::region_tests
cargo test --locked --release -p vela-core --lib module_timings -- --ignored --nocapture
cargo run --locked --release -p vela-core --example workload -- 10 100
cargo run --locked --release -p vela-core --example workload -- mixed
```

The [linked tests](../crates/vela-core/tests/linked.rs) exercise independent
bindings across threads. The [regional tests](../crates/vela-core/tests/demand.rs)
check a one-pixel observation of 100,000 rectangles, a second crop in the
same cell, a viewport change and equivalence across cell boundaries. The
[replay test](../crates/vela-core/tests/replay.rs) corrects an event suffix
and verifies pixels across a cell boundary.

The [workload](../crates/vela-core/examples/workload.rs) takes rounds,
simultaneous clients and an optional arrival interval in microseconds.
It compares cold requests, repeated frames, crops, edits and bindings
against `Config::reference`, which traverses the full viewport. All pixels
must match, including warmups. The [mixed workload](../crates/vela-core/examples/workload/mixed.rs)
also checks camera, time, state and topology changes, releases revision
handles during active work and checks resident counters.
