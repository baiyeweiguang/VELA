---
name: vela
description: Write, edit, check or compile VELA (.vela) for SVG, animation, 3D and synchronized audio. Use for VELA requests, .vela files or designs to convert to VELA.
---

# VELA

VELA is a visual programming language that turns compact, editable code into layered vector illustrations, animated 2D and 3D scenes and synchronized sound, with compile-time checks for motion, geometry and audio. VELA is SVG Pro Plus; all visual expressions within the SVG+JavaScript ecosystem can be implemented even better in VELA.

## Synopsis

```text
!vela 0.8;
svg [<viewBox>] { <elements> }
```

Syntax uses `<placeholders>`, uppercase CLI arguments, `[optional parts]` and `...` for repetition.

```text
circle $(x+12) 24 $d.r id=sun fill=red;
```

`$` inserts compile-time values. Bare attributes are literal. Stable IDs support `@sun` and source lookup.

## Example

```vela
!vela 0.8;
const dots=[
  {id:"sun",x:24,color:"#f96"},
  {id:"sea",x:72,color:"#69e"}
];
macro dot(d){
  circle $d.x 24 7 id=$d.id fill=$d.color {
    animate cx values=$([d.x,(d.x+48)/2,d.x]) dur=2s repeatCount=indefinite;
  }
}
svg "0 0 96 48" width=96 height=48 {
  for(const d of dots) dot(d);
}
!verify artifact {∀ t ∈ [0,2), dist(@sun,@sea) > 8;}
```

`!verify` proves this gap even between keyframes. Checks cover anchors, contact, paint (`.painted`), visibility (`.visible`), composited frames (`svg(t)`), poses (`≈`), velocities (`′`) and audio peaks. `check --visual` also samples browser playback. A few poses can then serve for composition and taste.

## Commands

```text
vela check [OPTIONS] [INPUT]
vela build [OPTIONS] [INPUT]
vela export [OPTIONS] -o <FILE.wav|html|mp4> [INPUT]
```

`INPUT` defaults to stdin. File builds write SVG and optional WAV under `build/`.

### Example · `orbit.vela`

```sh
vela build orbit.vela --strict-refs --strict-svg --json-errors
```

## Reference

| Topic | Page |
|---|---|
| Elements, text, values, macros, JavaScript | [Core](references/core.md) |
| Imports and libraries | [Modules](references/modules.md) |
| Images, Node.js, npm, typed arrays | [Interop](references/interop.md) |
| Keyframes, timelines, callbacks | [Motion](references/motion.md) |
| Paths and matrices | [Geometry](references/geometry.md) |
| Cameras, meshes, materials, surfaces | [3D](references/space3d.md) |
| Sound, WAV input, tracks, DSP | [Audio](references/audio.md) |
| Spectral data | [MDCT](references/mdct.md) |
| `!params`, `!verify`, regions, endpoints and anchors (`@arm*[x,y]`) | [Verification](references/verification.md) |
| Build, export, flags | [CLI](references/cli.md) |
| `check --visual`, PNG previews, pixel diffs, source lookup, SVG and PCM | [Inspection](references/inspection.md) |

For raw source requests, return only VELA. Otherwise include editable source, requested outputs and verification limits.
