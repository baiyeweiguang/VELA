# VELA · Vector Expression Language for Agents

**English** · [简体中文](README_CN.md)

**VELA** is a language for AI agents to create and revise graphics, animation and sound. A single program can describe a 3D scene, animate its camera and synchronize motion with audio. The compiler produces standard SVG and WAV files and can check the result against properties declared in the source.

<p align="center">
  <a href="examples/west-lake.svg"><img src="examples/west-lake.svg" width="800" alt="The camera circles a pavilion on West Lake at sunset as a covered boat passes and lantern reflections ripple across the water"></a>
  <br>
  <strong>Sunset over West Lake</strong> · <a href="examples/west-lake.vela">VELA source</a> · <a href="examples/west-lake.svg">Animated SVG</a>
</p>

## Six design principles

| Principle | In practice |
| --- | --- |
| **Compact** | Positional arguments and shared styles cut repetition. `circle 0 0 3 ...ink;` gives the center, radius and style in one line. |
| **Expressive** | Describe relationships with functions. In [Tailwind](examples/pelican.vela), the positions of the pedals determine how the pelican bends its legs. |
| **Observable** | [Trace an SVG element](docs/usage.md#svg-element-lookup) to its source or [inspect each macro call](docs/usage.md#observing-macro-calls-and-loop-iterations) and the shapes it produced. |
| **Editable** | Expose independent controls with `!params`. In [Projection](examples/verification/projection.vela), `tone` controls the timbre independently of the animation. |
| **Verifiable** | Prove that circles [stay apart across a range of inputs](examples/verification/geometry.vela), or check the [encoded animation](examples/verification/ring.vela) for errors between keyframes. |
| **Zero-Shot Friendly** | VELA builds on familiar SVG elements and JavaScript syntax. The [Model Guide](docs/model-guide.md) covers the basics in under 1,000 tokens. |

With `o200k_base`, the Model Guide takes 993 tokens excluding its final newline. The keywords `function`, `macro` and `return` each take one token in isolation.

## Language features

- **SVG** Keep SVG element names, attributes and the document tree. The compiler expands the program into SVG that browsers can render directly.
- **Compile-time computation** Generate geometry and keyframes with variables, functions, loops, branches and recursion.
- **Structural reuse** Share styles with attribute spreads, parameterize shapes with macros and import functions, components and sounds from [modules](docs/spec.md#11-modules).
- **3D graphics** Build meshes and curves with [`std:3d`](docs/std-3d.md). Set up cameras, materials, lights, shadows, outlines and [vector textures](docs/spec.md#98-mesh-textures).
- **Animation and audio** Drive keyframes and functions from a [timeline](docs/spec.md#25-timelines-and-function-sampling). Synthesize sounds with [`std:audio`](docs/std-audio.md), schedule [multiple tracks](examples/audio/) with `!sound` and [export WAV by track or render MP4](docs/usage.md#media-export).
- **Compile-time verification** [`!verify`](docs/verification.md) checks the current build, `!verify ideal` covers an input family and `!verify artifact` checks the exported SVG or WAV. Verify clearance, contact and containment across an animation, with failures traced to time and source. [`vela check --visual`](docs/verification.md#automatic-visual-inspection) samples layout and motion risks.

## A recursive tree

The `branch` macro draws a stem and splits it into two smaller branches. The function `spread` sets the angle at each fork. When the depth reaches zero, the macro draws a bud and stops.

```vela
!vela 0.8;
const ink={fill:"none",stroke:"#145764","stroke-linecap":"round"};
function spread(depth) { return 20+depth; }
macro bud() {
  circle 0 0 3 fill=#e86f47;
}
macro branch(depth,len,angle) {
  if (depth===0) { bud(); return; }
  line 0 0 0 $(-len) ...ink stroke-width=$(depth*0.8);
  for (const side of [-1,1]) {
    g transform=$(`translate(0 ${-len}) rotate(${angle(depth)*side})`) {
      branch(depth-1,len*.76,angle);
    }
  }
}
svg "-120 -165 240 180" {
  branch(5,48,spread);
}
```

<a href="examples/branches.svg"><img src="examples/branches.svg" alt="A five-level fractal tree with dark teal branches and orange buds" width="340"></a>

[VELA source](examples/branches.vela) · [Compiled SVG](examples/branches.svg)

Change the depth in `branch(5,48,spread)` from 5 to 7. The tree grows from 31 branches and 32 buds to 127 branches and 128 buds. Measured over each complete file with `o200k_base`, the compiled SVG grows from **3,510** to **14,521** tokens. Each VELA program takes **171 tokens**.

## Gallery

<table>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/pelican.svg"><img src="examples/pelican.svg" width="100%" alt="A pelican in a red scarf delivers mail by bicycle along the coast"></a><br>
      <strong>Tailwind</strong> · <a href="examples/pelican.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/pelican.svg">SVG</a><br>
      The compiler verifies foot contact with both pedals throughout the 10-second loop.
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
      The needle and arc share a timeline and a motion function.
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/crane-lantern.svg"><img src="examples/crane-lantern.svg" width="100%" alt="A teal butterfly circles a lantern painted with red-crowned cranes by a moonlit lake"></a><br>
      <strong>Crane Lantern</strong> · <a href="examples/crane-lantern.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/crane-lantern.svg">SVG</a><br>
      The crane pattern wraps around the lantern, which hides the butterfly as it passes behind.
    </td>
  </tr>
</table>

### Token counts

**Source and compiled output.** [Tailwind](examples/pelican.vela) takes **16,038 tokens** in VELA and 15,079 after `vela fmt --compact`. Both compile to the same [animated SVG](examples/pelican.svg) of 138,735 tokens.

**Hand-written SVG and VELA.** Two independent model sessions recreated Astrolabe and Orbit, one animation each. Each session received 16 PNG frames, sample times and the loop duration. It could use `<use>`, CSS and SMIL without seeing the original VELA or its compiled SVG.

| Work | Direct SVG | Readable VELA | Token difference | Relative change | Compact VELA |
| --- | ---: | ---: | ---: | ---: | ---: |
| Astrolabe | 3,821 | [899](examples/astrolabe.vela) | -2,922 | **-76.47%** | 799 |
| Orbit | 6,124 | [422](examples/orbit.vela) | -5,702 | **-93.11%** | 390 |

Counts use `o200k_base` in `tiktoken 0.14.0` over complete sources, including comments, whitespace and imports. Orbit calls `icosahedron(2)` and the count excludes the library implementation. The difference is readable VELA minus direct SVG, relative to direct SVG. The compact column shows the output of `vela fmt --compact` for reference.

Details of the artwork and motion differ. For example, the SVG recreation of Orbit approximates rotation and occlusion with 2D keyframes. The VELA source specifies the 3D model and camera motion. These comparisons measure source length and cannot predict savings at equal visual quality.

## Quick start

Give your agent the complete [VELA skill directory](skills/vela/) and ask it to “Draw a boat bobbing on the waves in VELA. Give me the `.vela` source and the animated SVG.”

Install the standalone VELA 0.8 CLI from the repository root with [stable Rust](https://rustup.rs/). It includes the standard libraries for 3D, audio and images and runs without Python.

```bash
cargo install --path crates/vela-cli --locked
vela build examples/pelican.vela --strict-refs --strict-svg
```

[Trace the pelican’s wing](docs/usage.md#svg-element-lookup) from its SVG ID to the source.

```bash
vela locate build/examples/pelican.svg --id steeringWing
```

The [musical ring](examples/verification/ring.vela) stays within 0.1 px of its intended radius with 71 segments per revolution. With `K=64`, the compiler pinpoints a deviation of 0.12045 px between keyframes.

```bash
vela check examples/verification/ring.vela --param K=71
```

For the [Python API](docs/usage.md#python-api), run `python -m pip install .`. It uses the same Rust compiler. The optional [`inspect_frames`](docs/usage.md#checking-compiled-output) tool traces a pixel at a given time back to the shapes that affect it.

For just the SVG, use `vela build examples/pelican.vela -o pelican.svg`.

In [Night Chimes](examples/modules/main.vela), the [animation](examples/modules/chimes.vela) and the [sound](examples/modules/music.vela) share one score. Run `vela build examples/modules/main.vela -O1 --stats` for an [incremental build](docs/usage.md#incremental-builds) of the SVG and WAV. Use `vela export examples/modules/main.vela -O1 -o chimes.html` for an [offline player](docs/usage.md#multi-file-projects).

For 3D animation, `-O1` compresses SVG while keeping frame transition times. `-O2` can also interpolate to reduce the number of keyframes. See [Compressing SVG animation](docs/usage.md#compressing-svg-animation).

For static 2D patterns, `-O1 --optimize-2d` lets the compiler [reuse shapes, paths and styles](docs/usage.md#reusing-static-2d-graphics).

## Examples and documentation

The top level of [examples/](examples/) contains 18 pairs of `.vela` programs and compiled `.svg` files. The [3D examples](examples/3d/) show how to model and animate a jellyfish, a lighthouse and a planetary reducer.

| Example | VELA source | Output |
| --- | --- | --- |
| Sunset over West Lake | [Camera projection, reflections and ripples](examples/west-lake.vela) | [Animation](examples/west-lake.svg) |
| Summit | [Independent motion, dynamic lighting and planar textures](examples/summit.vela) | [Animation](examples/summit.svg) |
| Twilight Viaduct | [Arc-length sampling along rails and carriage transforms](examples/viaduct.vela) | [Animation](examples/viaduct.svg) |
| Crane Lantern | [Curved UV mapping, dynamic clipping and nonuniform sampling](examples/crane-lantern.vela) | [Animation](examples/crane-lantern.svg) |
| Tailwind | [Inverse kinematics and SVG anchor verification](examples/pelican.vela) | [Animation](examples/pelican.svg) |
| Astrolabe | [Parameterized macros and layered rotation](examples/astrolabe.vela) | [Animation](examples/astrolabe.svg) |
| Orbit | [Camera motion and occlusion](examples/orbit.vela) | [Animation](examples/orbit.svg) |
| Dial | [Shared key times, sampled functions and easing](examples/dial.vela) | [Animation](examples/dial.svg) |
| Three Beats | [One beat grid for animation and sound](examples/beats.vela) | [Silent animation](examples/beats.svg) |
| Bézier Curve | [Adaptive subdivision and a moving ball](examples/curve.vela) | [Animation](examples/curve.svg) |
| Blink | [Path keyframes and clipping](examples/blink.vela) | [Animation](examples/blink.svg) |
| Planet and Moon | [CSS motion path and click to pause](examples/css.vela) | [Interactive](examples/css.svg) |
| SMIL Events | [Timelines, event chaining and click triggers](examples/smil.vela) | [Interactive](examples/smil.svg) |
| Donut | [A torus mesh with hidden lines removed](examples/visibility.vela) | [Still](examples/visibility.svg) |
| Lake Light | [Mountain ridges and reflections from the same seed](examples/reflection.vela) | [Still](examples/reflection.svg) |
| Fractal Tree | [Recursion and callbacks](examples/branches.vela) | [Still](examples/branches.svg) |
| Filters and Gradients | [Point arrays, forward references and filter composition](examples/filter.vela) | [Still](examples/filter.svg) |
| SVG and XHTML | [Mixed content and namespaces](examples/text-foreign.vela) | [Still](examples/text-foreign.svg) |

To reproduce Sunset over West Lake, pass `--projection-digits 2`. For Summit and Crane Lantern, use `--projection-digits 2 -O1`. The other examples use the defaults.

| Documentation | Contents |
| --- | --- |
| [Model Guide](docs/model-guide.md) | Compact instructions and complete examples for a model prompt |
| [Language specification](docs/spec.md) | SVG mapping, compile-time semantics, [built-in APIs](docs/spec.md#7-built-in-apis) and [JavaScript compatibility](docs/spec.md#8-javascript-compatibility) |
| [Compile-time verification](docs/verification.md) | Input domains, supported proofs, counterexamples and [protecting edits](docs/verification.md#checking-and-protecting-edits) |
| [Compiler manual](docs/usage.md) | Installation, CLI, Python API, diagnostics, debugging, import, optimization and [tests](docs/usage.md#testing-and-reproduction) |
| [`std:3d`](docs/std-3d.md) | Meshes, curves, surfaces, projection and [3D rendering](docs/std-3d.md#rendering) |
| [`std:audio`](docs/std-audio.md) | Oscillators, envelopes, mixing, effects, [WAV input](docs/std-audio.md#recorded-voice), PCM and MDCT |
| [`std:image`](docs/std-image.md) | Embed PNG, JPEG or WebP in SVG without Node.js |
| [JavaScript interop](docs/interop.md) | Call trusted local JavaScript and npm functions at compile time with `--node` |
