# VELA · Frame queries

Use ordinary `svg`. The built-in `time` is the observation time in seconds. A scene program can be observed repeatedly, in any order.

```vela
vela! 0.9;
params!(amp:ℝ[0,70]=40);
duration! 3s;
const speed=state.speed??2;
const radius=viewport.width>=640?5:6;
svg! "0 0 320 180" {
  rect! 0 0 320 180 fill=#132943;
  for (let i=0; i<16; i++) {
    const y=90+amp*Math.sin(time*speed+i*.4);
    circle! $(10+i*20-camera.eye[0]) $y $radius fill=#ffbe55;
  }
}
```

```sh
vela export wave.vela -o part.png --start .75 --viewport 640,360 --roi 128,64,256,128
vela export wave.vela -o pose.svg --start .75 --viewport 640,360
vela export wave.vela -o game.png --start .75 --state '{"speed":3}' --camera '{"eye":[4,0,10]}'
vela export wave.vela -o wave.mp4 --fps 30
```

Pass read-only JSON objects to `--state` and `--camera`. Camera fields include `eye`, `target`, `up`, `near` and `far`. `viewport.width` and `.height` describe the full view in pixels. ROI crops pixels only. SVG accepts the viewport for expressions and always covers the scene.

MP4 samples `time` directly with FFmpeg on PATH. Set playback length with [`duration! …;`](motion.md) or `--duration`.

Reuse `rev=Compiler(source).compile(target="program")` via `rev.evaluate("png", at=.75, viewport=(640,360), state={"speed":3}, camera={"eye":[4,0,10]})`. For a single pose, `rev.evaluate("inspect", object="bike.hub", at=1)` reads world geometry. Use `"verify"` with `expect={"center":[8,14]}` for exact equality. `rev.evaluate("wav", at=1, duration=.25)` returns a sound slice. Multiple clients can share `vela serve --stdio`.
