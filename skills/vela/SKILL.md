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
3. If the VELA CLI is available and the task permits it, check and compile using the actual filenames. Fix the first diagnostic and recheck. For sound use the export commands in [Audio](references/audio.md).

   ```sh
   python -m vela check scene.vela --strict-refs --strict-svg --json-errors
   python -m vela compile scene.vela -o scene.svg
   ```

4. When rendering is available, inspect placement, clipping and contrast. For motion, sample key poses and both sides of the loop boundary with `python -m vela render scene.vela --time 1 -o frame.png`, varying the time in seconds.
5. To trace a DOM element, compile with `--manifest scene.json` and run `python -m vela locate scene.svg --id panel`. Append `--path 2 1` for `children[2].children[1]`. Use the original SVG tree before runtime edits. The JSON includes the source location and macro calls.
6. Follow the requested output format. For raw source, return only the VELA program without Markdown or commentary. Otherwise provide the editable `.vela` source, requested outputs and any verification limits.
