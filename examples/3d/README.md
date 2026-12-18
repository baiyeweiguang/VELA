# SVG animation with `std:3d`

**English** · [简体中文](README_CN.md)

| Moon Jelly | Twilight Beacon |
| :---: | :---: |
| [![A moon jelly spreads its bell in deep water](moon-jelly.svg)](moon-jelly.svg) | [![An island lighthouse at sunset](twilight-beacon.svg)](twilight-beacon.svg) |
| [VELA source](moon-jelly.vela) · [Animated SVG](moon-jelly.svg) | [VELA source](twilight-beacon.vela) · [Animated SVG](twilight-beacon.svg) |

**Moon Jelly · 8 seconds** Bézier curves trace the bell and Catmull–Rom curves shape the tentacles. Four oral arms twist along curves. `getFrameAt` orients each cross section and `project` maps the two edges to the canvas. Translucent SVG gradients create shifts in color where the arms overlap.

**Twilight Beacon · 12 seconds** `lathe` revolves the tower profile, with alternating colors for groups of faces. `loft` joins the hull sections and `surface` shapes the billowing sail. The point light in the lantern room rotates with the beam, changing how the railing catches the light.

To rebuild both animations, run the [VELA CLI](../../docs/usage.md#installation-and-first-build) from the repository root.

```bash
vela build examples/3d/moon-jelly.vela -O1 --projection-digits 2 -o examples/3d/moon-jelly.svg
vela build examples/3d/twilight-beacon.vela -O1 --projection-digits 2 -o examples/3d/twilight-beacon.svg
```
