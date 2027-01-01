# VELA · Vector Expression Language for Agents

**English** · [简体中文](README_CN.md)

**VELA** is a language for AI agents to create and revise graphics, animation and sound. One program can describe a 3D scene, move its camera and synchronize motion with audio.

**VELA 0.9** compiles source into a [reusable scene program](docs/scene.md). Agents can branch from one revision, reuse geometry and inspect a frame at a chosen time, state, camera, viewport or region. The same program supplies vector exports, native frames and audio.

<p align="center">
  <a href="examples/west-lake.svg"><img src="examples/west-lake.svg" width="800" alt="The camera circles a pavilion on West Lake at sunset as a covered boat passes and lantern reflections ripple across the water"></a>
  <br>
  <strong>Sunset over West Lake</strong> · <a href="examples/west-lake.vela">VELA source</a> · <a href="examples/west-lake.svg">Animated SVG</a>
</p>

## Six design principles

| Principle | In practice |
| --- | --- |
| **Compact** | Positional arguments and shared styles cut repetition. `circle! 0 0 3 ...$ink;` gives the center, radius and style in one line. |
| **Expressive** | Describe relationships with functions. In [Tailwind](examples/pelican.vela), the positions of the pedals determine how the pelican bends its legs. |
| **Observable** | [Trace an SVG element](docs/usage.md#svg-element-lookup) to its source or [inspect each macro call](docs/usage.md#observing-macro-calls-and-loop-iterations) and the shapes it produced. |
| **Editable** | Expose independent controls with `params!`. In [Projection](examples/verification/projection.vela), `tone` controls the timbre independently of the animation. |
| **Verifiable** | Prove that circles [stay apart across a range of inputs](examples/verification/geometry.vela), or check that the [musical ring](examples/verification/ring.vela) plays each note within half a sample of its intended time. |
| **Zero-Shot Friendly** | Familiar SVG elements and JavaScript expressions make the [Model Guide](docs/model-guide.md) enough to get started. |

## Language features

- **SVG** Keep SVG element names, attributes and the document tree. The compiler expands the program into SVG that browsers can render directly.
- **Compile-time computation** Generate geometry and keyframes with variables, functions, loops, branches and recursion.
- **Structural reuse** Draw in local coordinates inside a named `g`, share one transform across its children and import parameterized macros from [modules](docs/spec.md#11-modules).
- **3D graphics** Build meshes and curves with [`std:3d`](docs/std-3d.md). Set up cameras, materials, lights, shadows, outlines and [vector textures](docs/spec.md#98-mesh-textures).
- **Animation and audio** Drive motion with [`time`, `timeline` and `keyframes`](docs/spec.md#24-animation-and-arrays) for direct frame sampling in MP4. Synthesize sounds with [`std:audio`](docs/std-audio.md), schedule [multiple tracks](examples/audio/) with `sound!` and [export WAV by track or render MP4](docs/usage.md#media-export).
- **Compile-time verification** [`verify!`](docs/verification.md) checks the current build, `verify! ideal` covers an input family and `verify! artifact` checks the exported SVG or WAV. Verify clearance, contact and containment across an animation, with failures traced to time and source.

## A recursive tree

The `branch` macro draws a stem and splits it into two smaller branches. The function `spread` sets the angle at each fork. When the depth reaches zero, the macro draws a bud and stops.

```vela
vela! 0.9;
const ink={fill:"none",stroke:"#145764","stroke-linecap":"round"};
function spread(depth) { return 20+depth; }
macro bud() {
  circle! 0 0 3 fill=#e86f47;
}
macro branch(depth,len,angle) {
  if (depth===0) { bud(); return; }
  line! 0 0 0 $(-len) ...$ink stroke-width=$(depth*0.8);
  for (const side of [-1,1]) {
    g! transform=$(`translate(0 ${-len}) rotate(${angle(depth)*side})`) {
      branch(depth-1,len*.76,angle);
    }
  }
}
svg! "-120 -165 240 180" {
  branch(5,48,spread);
}
```

<a href="examples/branches.svg"><img src="examples/branches.svg" alt="A five-level fractal tree with dark teal branches and orange buds" width="340"></a>

[VELA source](examples/branches.vela) · [Compiled SVG](examples/branches.svg)

Change the depth in `branch(5,48,spread)` from 5 to 7. The tree grows from 31 branches and 32 buds to 127 branches and 128 buds.

## Gallery

These SVGs play automatically in browsers. Open the interactive examples as standalone SVG files to use their controls.

<table>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/pelican.svg"><img src="examples/pelican.svg" width="100%" alt="A pelican in a red scarf delivers mail by bicycle along the coast"></a><br>
      <strong>Tailwind</strong> · <a href="examples/pelican.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/pelican.svg">SVG</a><br>
      The compiler verifies that both pedals stay on the crank circle and return to their starting points.
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/summit.svg"><img src="examples/summit.svg" width="100%" alt="Red and teal gondolas pass a cable tower against snowy mountains"></a><br>
      <strong>Summit</strong> · <a href="examples/summit.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/summit.svg">SVG</a><br>
      Windows and emblems move with the 3D cabins as they pass the tower.
    </td>
  </tr>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/3d/twilight-beacon.svg"><img src="examples/3d/twilight-beacon.svg" width="100%" alt="A lighthouse beam sweeps over the sea as a sailboat bobs at dusk"></a><br>
      <strong>Twilight Beacon</strong> · <a href="examples/3d/twilight-beacon.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/3d/twilight-beacon.svg">SVG</a><br>
      A point light turns with the beam, lighting the railing at the top.
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/3d/moon-jelly.svg"><img src="examples/3d/moon-jelly.svg" width="100%" alt="A glowing blue and violet jellyfish pulses its bell and trails translucent arms"></a><br>
      <strong>Moon Jelly</strong> · <a href="examples/3d/moon-jelly.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/3d/moon-jelly.svg">SVG</a><br>
      Tentacles follow 3D curves while four translucent oral arms twist like ribbons.
    </td>
  </tr>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/astrolabe.svg"><img src="examples/astrolabe.svg" width="100%" alt="Three layers of teal, violet and gold curves turn inside a graduated ring"></a><br>
      <strong>Astrolabe</strong> · <a href="examples/astrolabe.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/astrolabe.svg">SVG</a><br>
      One macro generates three layers of petals that rotate independently.
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/3d/planetary-reducer.svg"><img src="examples/3d/planetary-reducer.svg" width="100%" alt="An exploded planetary reducer reveals the sun gear, three planets and their carrier"></a><br>
      <strong>Planetary Reducer</strong> · <a href="examples/3d/planetary-reducer.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/3d/planetary-reducer.svg">SVG</a><br>
      Eight groups of parts slide apart and reassemble. The end view shows how the gears mesh.
    </td>
  </tr>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/dial.svg"><img src="examples/dial.svg" width="100%" alt="An orange needle swings back and forth as a teal arc grows and shrinks"></a><br>
      <strong>Dial</strong> · <a href="examples/dial.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/dial.svg">SVG</a><br>
      One eased angle controls both the needle and the arc.
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/crane-lantern.svg"><img src="examples/crane-lantern.svg" width="100%" alt="A teal butterfly circles a lantern painted with red-crowned cranes by a moonlit lake"></a><br>
      <strong>Crane Lantern</strong> · <a href="examples/crane-lantern.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/crane-lantern.svg">SVG</a><br>
      The crane pattern wraps around the lantern, which hides the butterfly as it passes behind.
    </td>
  </tr>
</table>

## Quick start

Give your agent the [VELA skill directory](skills/vela/) and ask it to draw a boat bobbing on the waves, returning the source and a preview at two seconds.

Install the CLI from the repository root with [stable Rust](https://rustup.rs/). Try [Three Beats](examples/beats.vela), a moving dot that reaches each marker as a note sounds.

```bash
cargo install --path crates/vela-cli --locked
vela check examples/beats.vela --strict-refs --strict-svg
vela build examples/beats.vela
vela export build/examples/beats.vprog -o beats.html

To call a host function, declare `extern function add(a,b);` in VELA and register it with the host SDK. See [host functions](docs/spec.md#host-functions) and the [script example](tests/extern/src/extern.vela).
Start with [JavaScript](docs/extern/javascript.md), [Python](docs/extern/python.md) or [C](docs/extern/c.md).
```

`check` validates the program and its claims. `build` saves the program in `build/examples/beats.vprog`. The file contains the source and its VELA modules, with time, state and parameters left open for later observations. External resources stay outside the file.

`export` accepts a `.vela` or `.vprog` file. With no output path, a project export writes SVG and, when sound is present, WAV. [Locate](docs/usage.md#svg-element-lookup) the first marker to see the loop iteration that drew it. Then change the number of notes in the [musical ring](examples/verification/ring.vela) and check the timing and spacing constraints again.

```bash
vela export examples/beats.vela
vela locate build/examples/beats.svg --index 3
vela check examples/verification/ring.vela --param N=24
```

### Choosing an output

One observation supplies the same `time` in seconds to every shape and camera. In Three Beats, `duration! 2s;` sets the default playback length and `circle! $(30+90*time) 50 10;` moves the dot 90 units per second. [Night Chimes](examples/modules/main.vela) uses the same score for its [swinging bells](examples/modules/chimes.vela) and [notes](examples/modules/music.vela).

- **Animated SVG** uses native tracks where possible and automatically samples other motion over the declared duration. Add `repeatCount=indefinite` to `duration! 4s` to loop the exported SVG. HTML adds synchronized audio for seekable scenes.
- **SVG and PNG snapshots** capture a single instant. Use `--start 0` for the first frame or choose another time, even outside the default playback window.
- **MP4** handles procedural motion, camera changes and occlusion. The native renderer evaluates each frame and passes it to [FFmpeg](https://ffmpeg.org/). Install `ffmpeg` with `libx264` on your `PATH` for this format.

```bash
vela export examples/pelican.vela -o pelican.svg
vela export examples/pelican.vela --start 2 -o pelican.png
vela export build/examples/beats.vprog -o beats.mp4 --fps 24
```

If the compiler cannot preserve motion in SVG, it reports the limitation. Choose an explicit snapshot or video. See [animation delivery](docs/spec.md#25-delivering-animation) for details. For the [Python API](docs/usage.md#python-api), install the same compiler with `python -m pip install .`.

## Examples and documentation

Try these two projects from the repository root. Both generate their own inputs.

- [Twin beacons](examples/beacon/main.vela) shows a standard library scene beside a [user element](examples/beacon/parts.vela). A ring and a short tone mark the right cube at 0.5 s. [Export a pose, WAV and video](docs/usage.md#twin-beacons).
- [Greeting script](examples/greet/main.vela) calls a [local module](examples/greet/messages.vela) without a canvas. [Run the source or a linked package](docs/usage.md#scripts).

The [examples directory](examples/) pairs source files with previews. The [3D examples](examples/3d/) include a jellyfish, a lighthouse and a planetary reducer.

| Example | VELA source | SVG preview |
| --- | --- | --- |
| Sunset over West Lake | [Camera projection, reflections and ripples](examples/west-lake.vela) | [Animated SVG](examples/west-lake.svg) |
| Summit | [Independent motion, dynamic lighting and planar textures](examples/summit.vela) | [Animated SVG](examples/summit.svg) |
| Twilight Viaduct | [Arc-length sampling along rails and carriage transforms](examples/viaduct.vela) | [Animated SVG](examples/viaduct.svg) |
| Crane Lantern | [Curved UV mapping, clipping and occlusion](examples/crane-lantern.vela) | [Animated SVG](examples/crane-lantern.svg) |
| Tailwind | [Inverse kinematics and pedal geometry](examples/pelican.vela) | [Animated SVG](examples/pelican.svg) |
| Astrolabe | [Parameterized macros and layered rotation](examples/astrolabe.vela) | [Animated SVG](examples/astrolabe.svg) |
| Orbit | [Camera motion and occlusion](examples/orbit.vela) | [Animated SVG](examples/orbit.svg) |
| Dial | [Shared angle and easing](examples/dial.vela) | [Animated SVG](examples/dial.svg) |
| Three Beats | [One beat grid for animation and sound](examples/beats.vela) | [Silent animation](examples/beats.svg) |
| Bézier Curve | [Adaptive subdivision and a moving ball](examples/curve.vela) | [Animated SVG](examples/curve.svg) |
| Blink | [Path keyframes and clipping](examples/blink.vela) | [Animated SVG](examples/blink.svg) |
| Planet and Moon | [Path motion and pause via `state.pausedAt`](examples/css.vela) | [Pause and resume](examples/css.svg) |
| Motion Along a Path | [Arc length, heading and local clocks](examples/motion.vela) | [Click to change color](examples/motion.svg) |
| Donut | [A torus mesh with hidden lines removed](examples/visibility.vela) | [Still](examples/visibility.svg) |
| Lake Light | [Mountain ridges and reflections from the same seed](examples/reflection.vela) | [Still](examples/reflection.svg) |
| Fractal Tree | [Recursion and callbacks](examples/branches.vela) | [Still](examples/branches.svg) |
| Filters and Gradients | [Point arrays, forward references and filter composition](examples/filter.vela) | [Still](examples/filter.svg) |
| SVG and XHTML | [Mixed content and namespaces](examples/text-foreign.vela) | [Still](examples/text-foreign.svg) |

| Documentation | Contents |
| --- | --- |
| [Model Guide](docs/model-guide.md) | Compact instructions and complete examples for a model prompt |
| [Native frames and shared revisions](docs/scene.md) | Time, state, camera and viewport inputs, regional crops, Python revisions and JSON Lines |
| [Language specification](docs/spec.md) | SVG mapping, compile-time semantics, [built-in APIs](docs/spec.md#7-built-in-apis) and [JavaScript compatibility](docs/spec.md#8-javascript-compatibility) |
| [Compile-time verification](docs/verification.md) | Input domains, supported proofs, counterexamples and [protecting edits](docs/verification.md#checking-and-protecting-edits) |
| [Compiler manual](docs/usage.md) | Installation, CLI, Python API, diagnostics, debugging, import, optimization and [tests](docs/usage.md#testing-and-reproduction) |
| [`std:3d`](docs/std-3d.md) | Meshes, curves, surfaces, projection and [3D rendering](docs/std-3d.md#rendering) |
| [`std:audio`](docs/std-audio.md) | Oscillators, envelopes, mixing, effects, [WAV input](docs/std-audio.md#recorded-voice), PCM and MDCT |
| [`std:image`](docs/std-image.md) | Embed PNG, JPEG or WebP in SVG |
