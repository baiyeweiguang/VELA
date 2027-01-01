---
name: vela
description: Write, edit, check or compile VELA (.vela) for SVG, animation, 3D and synchronized audio. Use for VELA requests, .vela files or designs to convert to VELA.
---

# VELA

VELA describes editable vector art, 2D and 3D animation and synchronized sound. See [frame queries](references/scene.md) for native pixels, host inputs and shared edits.

## Synopsis

```text
vela! 0.9;
svg! [<viewBox>] { <elements> }
```

Syntax uses `<placeholders>`, uppercase CLI arguments, `[optional parts]` and `...` for repetition.

```text
circle! $(x+12) 24 $d.r id=sun fill=red;
```

`$` inserts expressions. Bare attributes are literal. Use `time` in seconds to animate. Stable IDs support `@sun` and source lookup.

Use `function dot(x, **attrs){ fragment { circle! $x 3 2 ...$attrs; } }`. A trailing semicolon discards a final expression. `const f=dot(1,fill:"red");` only computes. `emit! $f;` submits once. `dot! 1 fill=red;` does both. Only explicit submissions contribute children.

## Example

```vela
vela! 0.9;
duration! 2s;
const x=keyframes(time,[[0,20],[1,42],[2,20]]);
svg! "0 0 96 48" width=96 height=48 {
  circle! $x 24 7 id=sun fill=#f96;
  circle! 72 24 7 id=sea fill=#69e;
}
verify! artifact {∀ t ∈ [0,2), dist(@sun,@sea) > 8;}
```

[Verification](references/verification.md) can check the gap between keyframes. For reusable parts, `g` supplies local coordinates and a shared transform. Name nested parts with `@bike.hub`.

## Commands

```text
vela check [OPTIONS] [INPUT]
vela build [OPTIONS] [INPUT]
vela export [OPTIONS] -o <FILE.png|svg|wav|html|mp4> [INPUT]
```

`INPUT` defaults to stdin. Build keeps time and inputs unbound in a `.vprog` file. Export accepts source or program. For SVG, omit `--start` for a complete document or specify seconds for one pose.

### Example · `orbit.vela`

```sh
vela check orbit.vela --strict-refs --strict-svg --json-errors
vela export orbit.vela -o pose.png --start .5
```

## Reference

| Topic | Page |
|---|---|
| Elements, text, values, macros, JavaScript | [Core](references/core.md) |
| Imports and libraries | [Modules](references/modules.md) |
| Image files and embedded data | [Images](references/interop.md) |
| Time, keyframes and delivery | [Motion](references/motion.md) |
| Paths and matrices | [Geometry](references/geometry.md) |
| Cameras, meshes, materials, surfaces | [3D](references/space3d.md) |
| Sound, WAV input, tracks, DSP | [Audio](references/audio.md) |
| Spectral data | [MDCT](references/mdct.md) |
| `params!`, `verify!`, regions, endpoints and anchors (`@arm*[x,y]`) | [Verification](references/verification.md) |
| Build, export, flags | [CLI](references/cli.md) |
| PNG previews, pixel diffs, source lookup, SVG and PCM | [Inspection](references/inspection.md) |

For raw source requests, return only VELA. Otherwise include editable source, requested outputs and verification limits.
