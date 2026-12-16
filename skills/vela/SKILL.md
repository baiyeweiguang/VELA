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
3. Local checks can use `vela` or `python -m vela` with actual filenames. `check --steps` also emits JSON Lines events.

   ```sh
   vela check scene.vela --strict-refs --strict-svg --json-errors
   vela build scene.vela
   ```

   Expect `build/scene.svg` plus `build/scene.wav` for sound. Add `-o scene.svg` for SVG alone.
4. Follow the requested format. For raw source, return only VELA without Markdown or commentary. Otherwise include editable `.vela` source, requested outputs and verification limits.

## Optional inspection methods

- A browser can reveal clipping or loop seams in the built SVG or the synchronized HTML from `vela export scene.vela -o scene.html`.
- `vela locate build/scene.svg --id panel` traces an element to its source and macro calls. `--path 2 1` selects `children[2].children[1]` in the compiled SVG.
- With `vela-svg[render]` and Chromium, `vela.preview.inspect_frames(vm, svg, [t], region=(x, y, 1, 1))` can trace a pixel at time `t` in seconds to candidate shapes. Here `svg` comes from `vm.compile(svg_only=True)`.
- `vela.Compiler(source, observe={"cue": callback}).compile()` gives the callback each `cue` expansion with its `nodes` and `sounds`, so a script can compare animation and sound start times.
