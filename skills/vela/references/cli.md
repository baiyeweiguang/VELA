# VELA · Command line

## Synopsis

```text
vela check  [OPTIONS] [INPUT]
vela build  [OPTIONS] [INPUT]
vela export [OPTIONS] -o <OUTPUT> [INPUT]
vela <COMMAND> --help
```

`INPUT` is a file or stdin (`-`, default). Python entry point `python -m vela`.

| Command | Result |
|---|---|
| `check` | Validate work or library including audio. Object failures show time and source when known. `--steps` traces execution. `--visual` [samples frames](inspection.md) |
| `build` | SVG and optional WAV under `build/`. `-o <SVG>` writes SVG alone and may skip audio. `-o -` for stdout (stdin default) |
| `export` | `-o <FILE.wav>`, `-o <FILE.html>`, `-o <FILE.mp4> [--fps <N>]` or `--format assets -o <DIR>` for separate assets with scripts, interaction or external files. `--duration <SECONDS>` bounds playback |
| `locate` | [Trace an SVG element](inspection.md) |

MP4 needs the `video` extra and Chromium. Integer fps 1–240, default 30. Set `--duration` for loops, unknown duration or silent stills.

```sh
vela export orbit.vela -o orbit.mp4 --duration 2 --fps 30
```

## Common options

| Option | Effect |
|---|---|
| `--strict-refs`, `--strict-svg` | Check IDs and local references, or SVG geometry, paths and SMIL timing |
| `--json-errors` | JSON Lines diagnostics |
| `--seed <SEED>` | Set the initial random sequence |
| `--param <NAME=VALUE>` | Override a numeric file input. Repeatable |
| `--manifest <FILE>` | Write compiler JSON, or `-` for stdout |
| `--baseline <FILE>` | Read a previous manifest and recheck protected results with matching settings |
| `--max-verification-steps <N>` | Bound verification work |
| `-O0`, `-O1`, `-O2` | Original, compact, adaptive interpolation. See `verification.optimization` at level 2 |
| `--sample-rate <HZ>` | 44100, 48000 (default) |
| `--track <ID>` | Select a track, repeatable |
| `--clip <MODE>` | `error` (default) or `hard` |
| `--module-root <DIR>`, `--no-imports`, `--node <PATH>` | [File access and trusted JS](interop.md) |

Build adds `--stats` (JSON on stderr), `--no-cache` and `--release` (`-O2` under `release/` by default).

## Example · `ring.vela`

```vela
!vela 0.8;
!params (N: ℕ[3,100]=12)
svg "0 0 60 60" { circle 30 30 $N; }
```

```sh
vela check ring.vela --param N=24 --manifest checks.json
vela check ring.vela --param N=24 --baseline checks.json
vela build ring.vela --strict-refs --strict-svg
vela export ring.vela -o ring.html --duration 6
```
