# Migrating from the frozen 0.9 frontend

This directory is independent of the compiler. Use an old executable built from
`b7ac59a7543557dfcdf505a2fa58bf124bb3e0ab`. The version in a source header
does not select a grammar. Run these commands from the repository root with
Python 3.10 or newer. Use a fresh directory for each output.

```sh
work=$(mktemp -d)
base=b7ac59a7543557dfcdf505a2fa58bf124bb3e0ab
mkdir "$work/old"
git archive "$base" | tar -x -C "$work/old"
cargo build --locked --manifest-path "$work/old/Cargo.toml" -p vela-cli --target-dir "$work/target"
export LEGACY_VELA="$work/target/debug/vela"
CANDIDATE_VELA="$CANDIDATE" python3 -m unittest discover tools/migration
python3 tools/migration/migrate.py "$work/old/examples/beacon/main.vela" --legacy "$LEGACY_VELA"
```

Preview writes JSON on stdout. Each module has an edit list with old and new
spelling, original line and column (one-based), and original and output
Unicode character offsets (zero-based). Apply edits in ascending original
offset order, copying intervening text verbatim. The call inventory marks
implicit child submission separately from ordinary computation. Translated
source retains original semicolons. Unsupported semantics produce issues,
null source and exit status 2. Parse and archive failures produce status 1.

The tool runs the old unit parser on each source, including embedded source.
It uses the resulting statement kinds and offsets. The lexical scanner locates
delimiters and file directives omitted from the unit statement list. It
cannot resolve arbitrary aliases, imported signatures or dynamically selected
collectors. Inspect the call inventory before publishing converted libraries.
A single literal point scene has a direct record conversion. More complex
spaces, ambient queries, texture blocks and duration/waveform events need
author review. They never become privileged suffix directives.

## Archives

Use a linked archive to carry file dependencies. Single source and unit inputs
contain one module. Rebuild standalone source projects with dependencies after
migrating all modules. The tool validates the old payload checksum and bounded
zlib stream (64 MiB cap), rejects unsafe module paths, and ignores saved
instructions. Use trusted projects only. Recompilation can read resources.
External resources stay outside the embedded source graph. Programs that import JavaScript are unsupported.

```sh
(cd "$work/old/examples/beacon" && "$LEGACY_VELA" build main.vela --module-root . -o "$work/old.vprog")
(cd "$work/old/examples/beacon" && "$LEGACY_VELA" build --unit parts.vela --module-root . -o "$work/parts.vprog")
python3 tools/migration/migrate.py "$work/old.vprog" --legacy "$LEGACY_VELA" \
  --out "$work/linked" --candidate "$CANDIDATE" > "$work/linked.json"
python3 tools/migration/migrate.py "$work/parts.vprog" --legacy "$LEGACY_VELA" \
  --out "$work/unit" --candidate "$CANDIDATE" > "$work/unit.json"
```

Without `--candidate`, only new source files are written. The output directory
must not exist. A candidate build creates `rebuilt.vprog` inside it. A failed
build leaves the source for review. The old archive is never overwritten.

## Acceptance

- **T06** Run `python3 tools/migration/projection.py "$CANDIDATE" "$WITHOUT_3D"`.
  The second executable must be built with the provider physically absent.
  Omitting it checks only the full build. The local module implements axial
  perspective directly. It has no 3D import. Check ordered circles, SVG bytes,
  PNG bytes, a different focal length before and after emission, origins, two
  aliases, groups, source-free playback, incompatible unit replacement and
  missing imports. The observation pair (55,55) comes from fx=50, followed by
  (60,50) with fx=100.
- **T07** Run `python3 tools/migration/freeze.py "$CANDIDATE" "$work/poses" --compare > "$work/poses.json"`.
  The nine filenames are fixed in [legacy.json](legacy.json), even when their
  new sources contain zero legacy blocks. Hashes are SHA-256 of UTF-8 source
  bytes and unmodified SVG and PNG files from `export --start 0 --no-cache`.
  Run from the old checkout without `--compare` to reproduce the reference.
  Run the full two-pose check with
  `python3 tools/migration/poses.py "$LEGACY_VELA" "$CANDIDATE" "$work/old" "$work/both" > "$work/both.jsonl"`.
  It checks old input identities, exact SVG and PNG bytes at 0 and 1 second,
  origin counts, positive coordinates, file names and random draw counts.
  Inspect resource paths and individual call stacks in the saved manifests.
- **T08** and **T09** require the separate local M1 suite under
  `benchmarks/m1/` (ignored by Git). T09 also accepts an external fixture
  directory via `--fixtures`.
- **T08** Run `python3 tools/migration/beats.py "$CANDIDATE" benchmarks/m1/fixtures/m1`.
  To check the baseline, use the old executable and old m1 fixture directory.
  Each export runs under the existing network sandbox with only a linked
  archive present. Check 48 SVG and PNG frames per variant, stereo PCM16,
  starts, duration, color and pitch locality. Also run
  `python3 benchmarks/m1/accept.py "$CANDIDATE_BUILD" --kind m1 --out "$work/native"`
  and repeat with `--kind macro` in a separate output directory
  for native RGBA, floating PCM, frame 24 provenance at (252,80), the x=272
  counterexample, timestamps, edit invalidation and numeric paths.
  Run `python3 tools/migration/beats.py "$CANDIDATE" benchmarks/m1/fixtures/user-pcm`
  separately for the arbitrary read callback. Only the scalar adapters have
  a measured reuse guarantee here.
- **T09** Use a trusted extracted audit suite. `$SUITE` points at its
  `implementation` directory. The script executes copies of the suite's Python
  and Rust code, preserving original assertions. The target must have a debug
  vela-core rlib compatible with the probe. Never run an untrusted suite.

```sh
python3 tools/migration/replay.py "$SUITE" "$work/frozen" "$LEGACY_VELA" "$work/target" \
  --fixtures "$work/old/benchmarks/m1/fixtures"
python3 tools/migration/replay.py "$SUITE" "$work/current" "$CANDIDATE" "$CANDIDATE_TARGET" \
  --legacy "$LEGACY_VELA"
python3 tools/migration/replay.py "$SUITE" "$work/adapted" "$CANDIDATE" "$CANDIDATE_TARGET" \
  --legacy "$LEGACY_VELA" --adapt-order
```

The direct candidate command intentionally exits nonzero on 488cf3f.
Both explicit writes survive in order and order_bad. Duplicate validation
rejects both before evaluation. The latter returns E_DUP_ATTR where the old
assertion expects E_SVG_VALUE (43/44). Of the 96 identities in pairs.json,
94 still link. Four more link (mod_alias, mod_nested, mod_paren, tag_native),
giving 98 matching pairs. Rejected inputs never count as successful links.

The separate adapted run writes the second attribute through a spread so
both expressions still evaluate in order. It passes 44/44 and links all 96
original pairs plus the four above. Only this run changes those two inputs.
The archived audit assertions remain unchanged. Reviewed ports in audit.json
are bound to input hashes, including the embedded more.py fixtures. Unexpected
unsupported inputs stop the run with blocked.json. Additional --overrides
use case/main.vela, case/lib.vela or more.py under the given directory.
Each run retains per-case commands and errors under `implementation/results`.
Check the identities of the 96 pairs and classify any changed diagnostics.
The old whole-only cases were mod_alias, mod_nested, mod_paren, script_dead
(E_SIGNATURE), script_const and script_main (E_MODULE).

## Source cost

Run `python3 tools/migration/cost.py "$LEGACY_VELA"` with tiktoken 0.14.0.
Count complete UTF-8 files including final newlines, independently encoded
with o200k_base. The syntax-only counter replays only the old tag suffixes
and recognized directive moves over the baseline. It excludes new emit
expressions, declarations, PCM adapters and camera changes. The full corpus
includes pending files, listed in the result. These measurements exclude
chat text, compiler output and generated assets.

### Compare Python discovery by method ID

Use a separate exported source tree per run. Build the Python extension and CLI
from the same revision, put that tree's Python package first on PYTHONPATH,
and put its CLI first on PATH. Verify the paths before running discovery.

```sh
python3 -c 'import shutil, sys, vela, vela._core; print(sys.executable, vela.__file__, vela._core.__file__, shutil.which("vela"))'
python3 -m unittest discover -s tests -t .
VELA_TEST_SUITE=full python3 -m unittest discover -v -s tests -t . >full.log 2>&1
```

Collect three verbose logs. Use the old tool and original fixtures for the
baseline, then the candidate with unchanged migration inputs and with the
revised inputs. Keep dependencies and discovery settings fixed. The optional
historical log may be nonverbose. Its missing IDs cannot establish a pass.

```sh
python3 tools/migration/compare_discovery.py baseline.log unchanged.log revised.log \
  --historic original.log >discovery.json
LEGACY_VELA="$LEGACY_VELA" CANDIDATE_VELA="$CANDIDATE" python3 -m unittest discover -s tools/migration
```

The report groups failures by fully qualified method, preserving each failing
subtest's label and original log line. It rejects incomplete logs and mismatched
method sets. A new skip is reported separately. Inspect changed inputs and the
underlying diagnostics before attributing a result to a runtime change.
