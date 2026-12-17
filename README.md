# VELA · Vector Expression Language for Agents

**English** · [简体中文](README_CN.md)

**VELA** lets language models describe graphics and animation with fewer tokens. It keeps the SVG document model and adds compact syntax, compile-time computation and reusable structures.

<p align="center">
  <a href="examples/west-lake.svg"><img src="examples/west-lake.svg" width="800" alt="The camera circles a pavilion on West Lake at sunset as a covered boat passes and lantern reflections ripple across the water"></a>
  <br>
  <strong>Sunset over West Lake</strong> · <a href="examples/west-lake.vela">VELA source</a> · <a href="examples/west-lake.svg">Animated SVG</a>
</p>

## Features

- **Token efficiency** Compact syntax, positional arguments and keywords chosen with tokenizers in mind reduce repetition.
- **Compile-time computation** Generate geometry and keyframes with variables, functions, loops, branches and recursion.
- **Structural abstraction** Define styles and graphics once with attribute spreads and parameterized macros. Share functions, components and sounds across files with [modules](docs/spec.md#11-modules).
- **3D graphics** Use meshes, cameras, materials, multiple lights, cast shadows, outlines and [vector textures](docs/spec.md#98-mesh-textures). Import [`std:3d`](docs/std-3d.md) to create solids, sample curves and plan motion.
- **Animation** Synchronize keyframes and time-dependent functions on a [timeline](docs/spec.md#25-timelines-and-function-sampling).
- **Audio** Schedule [multiple tracks](examples/audio/) with `!sound` and [export WAV by track](docs/usage.md#media-export). Combine oscillators, envelopes, filters and reverb from [`std:audio`](docs/std-audio.md) and [share time marks with animation](examples/audio/chimes.vela).
- **SVG compatibility** Use the full range of SVG elements and attributes and compile directly to standard SVG.
- **LLM support** Familiar JavaScript syntax and a small standard library keep the learning cost low. Agents can [step through a program](docs/usage.md#step-debugging-and-source-tracing) or [inspect what each macro call produces](docs/usage.md#observing-macro-calls-and-loop-iterations) in Python.

## Why VELA?

SVG describes graphics in XML. A model writing SVG repeatedly emits tags and attribute names and often lists every coordinate, transform and keyframe. A pattern that follows a simple rule can expand into a long document.

VELA uses SVG as its compilation target. Authors keep element names, attributes and the document tree, express geometry with functions and reuse structures with macros. The compiler evaluates the program, expands macros and serializes SVG that browsers can render and animate directly.

VELA builds on programming knowledge that general-purpose models already have. It needs no specialized training or custom tokenizer. With `o200k_base`, each of `function`, `macro` and `return` encodes as one token in isolation. The [Model Guide](docs/model-guide.md) includes two complete examples and fits in 1,000 tokens, excluding its final newline.

### A recursive tree

The `branch` macro creates two branches at each fork. `spread` computes the angle from the remaining depth and `...ink` shares a line style. At depth zero, `bud` draws a flower bud at the tip.

```vela
!vela 0.6;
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

**The goal is to let a model express more visual detail with fewer tokens.**

## Gallery

<table>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/pelican.svg"><img src="examples/pelican.svg" width="100%" alt="A white pelican rides a red bicycle along the coast, its scarf fluttering"></a><br>
      <strong>Tailwind</strong> · <a href="examples/pelican.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/pelican.svg">SVG</a><br>
      Pedal positions determine the angles of the legs.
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
      <a href="examples/orbit.svg"><img src="examples/orbit.svg" width="100%" alt="A camera circles a teal icosahedron and two gold orbits"></a><br>
      <strong>Orbit</strong> · <a href="examples/orbit.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/orbit.svg">SVG</a><br>
      As the camera circles the icosahedron, the orbits pass in and out of view.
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

### Token counts for hand-written SVG and VELA

We sampled 19 PNG frames from Tailwind, 16 from Astrolabe and 16 from Orbit. Three independent model sessions each recreated one animation in SVG from the frames, sample times and loop duration. They could use `<use>`, CSS and SMIL. None saw the original VELA or its compiled SVG.

| Work | Direct SVG | Readable VELA | Token difference | Relative change | Compact VELA |
| --- | ---: | ---: | ---: | ---: | ---: |
| Tailwind | 8,353 | [6,852](examples/pelican.vela) | -1,501 | **-17.97%** | 6,036 |
| Astrolabe | 3,821 | [899](examples/astrolabe.vela) | -2,922 | **-76.47%** | 799 |
| Orbit | 6,124 | [422](examples/orbit.vela) | -5,702 | **-93.11%** | 390 |

Counts use `o200k_base` in `tiktoken 0.14.0` over complete sources, including comments, whitespace and imports. Orbit calls `icosahedron(2)` and the count excludes the library implementation. The difference is readable VELA minus direct SVG, relative to direct SVG. The compact column shows the output of `python -m vela fmt --compact` for reference.

Details of the artwork and motion differ. For example, the SVG recreation of Orbit approximates rotation and occlusion with 2D keyframes. The VELA source specifies the 3D model and camera motion. These three comparisons measure source length and cannot predict savings at equal visual quality.

## Quick start

Give your agent the complete [VELA skill directory](skills/vela/) and ask it to “Draw a boat bobbing on the waves in VELA. Give me the `.vela` source and the animated SVG.”

Run these commands from the repository root with Python 3.10 or later.

```bash
python -m vela check examples/pelican.vela --strict-refs --strict-svg
python -m vela build examples/pelican.vela
```

Open `build/examples/pelican.svg` in a browser to check the animation. To find where the wing shape is defined, [trace its SVG ID](docs/usage.md#svg-element-lookup) back to the source.

```bash
python -m vela locate build/examples/pelican.svg --id wing
```

If you know the time and pixel coordinates, Python's optional [`inspect_frames`](docs/usage.md#checking-compiled-output) can help identify which shapes affect that pixel.

For just the SVG, use `python -m vela build examples/pelican.vela -o pelican.svg`.

[Night Chimes](examples/modules/main.vela) imports its score from the adjacent [music.vela](examples/modules/music.vela) with `import { notes } from music;`. The same notes drive both the motion and the sound. Run `python -m vela build examples/modules/main.vela -O1 --stats` for an [incremental build](docs/usage.md#incremental-builds) of the SVG and WAV. Use `python -m vela export examples/modules/main.vela -O1 -o chimes.html` for an [offline player](docs/usage.md#multi-file-projects).

For 3D animation, `-O1` compresses SVG while keeping frame transition times. `-O2` can also interpolate to reduce the number of keyframes. See [Compressing SVG animation](docs/usage.md#compressing-svg-animation).

For static 2D patterns, `-O1 --optimize-2d` lets the compiler [reuse shapes, paths and styles](docs/usage.md#reusing-static-2d-graphics).

Basic 3D primitives, `!space3d` and `camera.project` work in pure Python. Install the [C++20 extension](docs/std-3d.md#installation-and-verification) with `python -m pip install ./native` for programs that import `std:3d`, such as [Orbit](examples/orbit.vela) and [Donut](examples/visibility.vela). Multiple lights, materials, shadows and outlines also require it. Once installed, C++ handles 3D rendering by default. Use `--backend cpp` to select the C++ virtual machine.

## Examples and documentation

The top level of [examples/](examples/) contains 18 pairs of `.vela` programs and compiled `.svg` files. The [3D examples](examples/3d/) use `std:3d` to model a jellyfish and an island lighthouse at dusk.

| Example | VELA source | Output |
| --- | --- | --- |
| Sunset over West Lake | [Camera projection, reflections and ripples](examples/west-lake.vela) | [Animation](examples/west-lake.svg) |
| Summit | [Independent motion, dynamic lighting and planar textures](examples/summit.vela) | [Animation](examples/summit.svg) |
| Twilight Viaduct | [Arc-length sampling along rails and carriage transforms](examples/viaduct.vela) | [Animation](examples/viaduct.svg) |
| Crane Lantern | [Curved UV mapping, dynamic clipping and nonuniform sampling](examples/crane-lantern.vela) | [Animation](examples/crane-lantern.svg) |
| Tailwind | [Joint movement and function sampling](examples/pelican.vela) | [Animation](examples/pelican.svg) |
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
| [Compiler manual](docs/usage.md) | Installation, CLI, Python API, diagnostics, debugging, import, optimization and [tests](docs/usage.md#testing-and-reproduction) |
| [`std:3d`](docs/std-3d.md) | Meshes, curves, surfaces, projection and [native extensions](docs/std-3d.md#installation-and-verification) |
| [`std:audio`](docs/std-audio.md) | Oscillators, envelopes, mixing, effects, PCM and MDCT |
| [`std:image`](docs/std-image.md) | Embed PNG, JPEG or WebP in SVG without Node.js |
| [JavaScript interop](docs/interop.md) | Call trusted local JavaScript and npm functions at compile time with `--node` |
