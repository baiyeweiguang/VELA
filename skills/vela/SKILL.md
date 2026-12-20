---
name: vela
description: Write, edit, check or compile VELA (.vela) for SVG, animation, 3D and synchronized audio. Use for VELA requests, .vela files or designs to convert to VELA.
---

# VELA

Prefer one file. Start with `!vela 0.8;` or keep the existing version when editing. Draw back to front in one `svg` root with a `viewBox`. Macros emit elements. JavaScript computes values at compile time. Insert a whole value with `$x`, `$d.x`, `$dots[i].x` or `$(x+12)`.

```vela
!vela 0.8;
const dots=[
  {id:"sun",x:24,color:"#f96"},
  {id:"sea",x:72,color:"#69e"}
];
macro dot(d){
  circle $d.x 24 12 id=$d.id fill=$d.color {
    animate r values="12;16;12" dur=2s repeatCount=indefinite;
  }
}
svg "0 0 96 48" {
  for(const d of dots) dot(d);
}
```

For local edits, group each object's parameters together. Use stable SVG IDs so `vela locate` can trace a single instance after edits.

## References on demand

Core covers everyday SVG syntax. Each reference includes a runnable example.

| Task | Reference |
| --- | --- |
| SVG syntax, text, JavaScript, macros | [Core](references/core.md) |
| Multi-file projects | [Modules](references/modules.md) |
| Embed images, call Node.js or npm | [Interop](references/interop.md) |
| Keyframes, timelines, sampled transforms | [Motion](references/motion.md) |
| Paths and matrices | [Geometry](references/geometry.md) |
| 3D scenes | [3D](references/space3d.md) |
| Sound, effects, tracks, playback | [Audio](references/audio.md) |
| Grouped spectral data | [MDCT](references/mdct.md) |
| Declare input ranges, verify properties, locate objects or compare outputs | [Verification](references/verification.md) |

## Build or check

```sh
vela build scene.vela --strict-refs --strict-svg --json-errors
```

This checks IDs, local references, geometry, paths and SMIL timing, then writes `build/scene.svg` and optional `build/scene.wav`. Add `-o scene.svg` for SVG alone. For validation only, use `check` with the same strict flags. `--json-errors` emits JSON Lines. `check --steps` traces execution. With the Python package, `python -m vela` runs the same CLI.

For raw source requests, return only VELA. Otherwise include editable source, requested outputs and verification limits.
