---
name: vela
description: Write, edit, check or compile VELA (.vela) for SVG, animation, 3D and synchronized audio. Use for VELA requests, .vela files or designs to convert to VELA.
---

# VELA

Load references as needed.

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
| Trace pixels or elements, check macro timing, compare SVG or WAV | [Verification](references/verification.md) |

Prefer one file. Start with `!vela 0.7;` or keep the existing version. Draw back to front in one `svg` root with a `viewBox`.

## Local checks

```sh
vela check scene.vela --strict-refs --strict-svg --json-errors
vela build scene.vela
```

With the Python package, `python -m vela` runs the same CLI. `check --steps` emits JSON Lines. `build` writes `build/scene.svg` and optional `build/scene.wav`. Add `-o scene.svg` for SVG alone.

For raw source requests, return only VELA. Otherwise include editable source, requested outputs and verification limits.
