---
name: vela
description: Write, edit, check and compile VELA (.vela) programs for SVG illustrations, animation, 3D scenes and synchronized audio. Use when the user requests VELA code, supplies a .vela file or asks to convert a design into VELA.
---

# VELA

Read [Core](references/core.md) once for SVG syntax, raw text blocks, compile-time JavaScript and macros. Then read only the bundled references needed for the task. Default to a self-contained program unless the task calls for multiple files.

| Task | Read |
| --- | --- |
| Sharing code across .vela files | [Modules](references/modules.md) |
| Keyframes, timelines, sampled transforms | [Motion](references/motion.md) |
| Matrix operations, points along a path | [Geometry](references/geometry.md) |
| 3D scenes | [3D](references/space3d.md) |
| Sound synthesis, filtering, effects, tracks, audiovisual export | [Audio](references/audio.md) |
| Decoding grouped spectral data | [Audio](references/audio.md) and [MDCT](references/mdct.md) |

## Write and verify

1. Start new files with `!vela 0.5;`. Keep existing version declarations when editing. Emit one `svg` root in the entry file. Use `tag {|literal text|}` for labels, CSS and browser scripts.
2. Choose a `viewBox` and draw 2D elements from back to front. Use loops for repeated shapes and macros for reusable components.
3. If allowed, run `vela` or `python -m vela` with actual filenames. Fix the first diagnostic and recheck. Add `--steps` to `check` for JSON Lines events.

   ```sh
   vela check scene.vela --strict-refs --strict-svg --json-errors
   vela build scene.vela
   ```

   Expect `build/scene.svg` plus `build/scene.wav` for sound. Add `-o scene.svg` for SVG alone.
4. When available, use `vela render scene.vela --time 1 -o frame.png` to check placement, clipping and contrast at key poses. Check a two-second loop with `vela diff scene.vela --time 0 1.99 -o delta.png`. Compare revisions with `vela diff old.svg --against new.svg --time 0 1 1.99` for JSON on sampled frames, SVG changes and adjacent WAVs.
5. Trace source and macro calls with `vela locate build/scene.svg --id panel`. Append `--path 2 1` for `children[2].children[1]` in the original DOM before runtime edits.
6. Follow the requested format. For raw source, return only VELA without Markdown or commentary. Otherwise include editable `.vela` source, requested outputs and verification limits.
