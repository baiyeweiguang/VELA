# 3D animation in VELA

**English** · [简体中文](README_CN.md)

| Moon Jelly | Twilight Beacon |
| :---: | :---: |
| [![A moon jelly spreads its bell in deep water](moon-jelly.svg)](moon-jelly.svg) | [![An island lighthouse at sunset](twilight-beacon.svg)](twilight-beacon.svg) |
| [VELA source](moon-jelly.vela) · [Animated SVG](moon-jelly.svg) | [VELA source](twilight-beacon.vela) · [Animated SVG](twilight-beacon.svg) |

**Moon Jelly · 8 seconds** Bézier curves trace the bell and Catmull–Rom curves shape the tentacles. Four oral arms twist along curves. `getFrameAt` orients each cross section and `project` maps the two edges to the canvas. Translucent SVG gradients create shifts in color where the arms overlap.

**Twilight Beacon · 12 seconds** `lathe` revolves the tower profile, with alternating colors for groups of faces. `loft` joins the hull sections and `surface` shapes the billowing sail. The point light in the lantern room rotates with the beam, changing how the railing catches the light.

**Planetary Reducer · 14 seconds** Revolved profiles form the bearings and gears. Eight groups separate along the shaft, pause for labels, then reassemble. The end view reuses the same meshes. Teeth and bores are simplified for illustration.

[![A planetary reducer separates and reassembles beside an end view](planetary-reducer.svg)](planetary-reducer.svg)

[VELA](planetary-reducer.vela) · [SVG](planetary-reducer.svg)

**Planetary Drive · 8 seconds** With the ring fixed, the sun gear turns four times as fast as the carrier. Each planet turns twice as fast as the carrier in the opposite direction. The simplified teeth illustrate the speed ratios. The three planets share one animated orbit and each has its own spin.

[VELA](planetary-drive.vela) · [SVG](planetary-drive.svg)

Run the [VELA CLI](../../docs/usage.md#media-export) from the repository root to rebuild all four looping SVGs. Add `--start 0` to save the first frame separately.

```bash
vela export examples/3d/moon-jelly.vela -O1 --projection-digits 2 -o examples/3d/moon-jelly.svg
vela export examples/3d/twilight-beacon.vela -O1 --projection-digits 2 -o examples/3d/twilight-beacon.svg
vela export examples/3d/planetary-reducer.vela -O2 --projection-digits 2 -o examples/3d/planetary-reducer.svg
vela export examples/3d/planetary-drive.vela -O2 --projection-digits 3 -o examples/3d/planetary-drive.svg
vela export examples/3d/moon-jelly.vela -o moon-jelly.mp4
```
