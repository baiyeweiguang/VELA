# VELA · Command line

## Synopsis

```text
vela check  [OPTIONS] [INPUT]
vela build  [OPTIONS] [INPUT]
vela export [OPTIONS] [INPUT] [-o <OUTPUT>]
vela <COMMAND> --help
```

`INPUT` is a file or stdin (`-`, default). Python entry point `python -m vela`.

| Command | Result |
|---|---|
| `check` | Validate work or library including audio. Object failures show time and source when known. `--steps` traces execution |
| `build` | Compile source to `build/NAME.vprog` or `-o FILE.vprog`. Rebind time, parameters, state and camera on export |
| `export` | Output by extension. Without `-o`, a file gives project SVG and optional WAV. Piped input defaults to SVG stdout |
| `serve --stdio` | Share immutable revisions and run [frame queries](scene.md) |
| `locate` | [Trace an SVG element](inspection.md) |

Use `--viewport 640,480` for PNG, SVG or MP4. Add `--roi 0,0,128,128` for pixel crops in PNG or MP4. [Frame queries](scene.md) can also bind state and camera.

For [motion](motion.md), SVG without `--start` uses native tracks or automatic vector sampling. Use `--start 0` for the first pose. MP4 uses native frames and FFmpeg on PATH. Integer fps 1–240, default 30. Set length with `duration!` or `--duration`.

```sh
vela export orbit.vela -o orbit.mp4 --duration 2 --fps 30
```

## Options for `check` and `export`

| Option | Effect |
|---|---|
| `--strict-refs`, `--strict-svg` | Check IDs and local references, or SVG geometry and paths |
| `--json-errors` | JSON Lines diagnostics |
| `--seed <SEED>` | Set the initial random sequence |
| `--param <NAME=VALUE>` | Override a numeric file input. Repeatable |
| `--state '{"speed":3}'`, `--camera '{"eye":[4,0,10]}'` | Read-only JSON objects for this observation |
| `--manifest <FILE>` | Write compiler JSON, or `-` for stdout |
| `--baseline <FILE>` | Read a previous manifest and recheck protected results with matching settings |
| `--max-verification-steps <N>` | Bound verification work |
| `-O0`, `-O1`, `-O2` | SVG optimization level |
| `--sample-rate <HZ>` | 44100, 48000 (default) |
| `--track <ID>` | Select a track, repeatable |
| `--clip <MODE>` | `error` (default) or `hard` |
| `--module-root <DIR>`, `--no-imports` | [File access](interop.md) |

Project export adds `--stats` (JSON on stderr), `--no-cache` and `--release` (`-O2` under `release/` by default).

## Example · `ring.vela`

```vela
vela! 0.9;
params! (N: ℕ[3,100]=12)
svg! "0 0 60 60" { circle! 30 30 $N; }
```

```sh
vela check ring.vela --param N=24 --manifest checks.json
vela check ring.vela --param N=24 --baseline checks.json
vela build ring.vela
vela export build/ring.vprog -o ring.html --duration 6
```
