"""Verify both sides of the script build boundary after the default Rust tests."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def cargo(command, *args):
    return subprocess.check_output(
        ["cargo", command, "--locked", "--offline", "-p", "vela-cli", *args],
        text=True,
    )


def build(destination, *features):
    output = cargo("build", "--message-format=json", *features)
    binaries = [
        item["executable"]
        for item in map(json.loads, output.splitlines())
        if item["reason"] == "compiler-artifact" and item["target"]["name"] == "vela"
        and item.get("executable")
    ]
    binary, = binaries
    # Check Cargo's actual inputs on both sides so a rename cannot hide a backend.
    inputs = Path(binary).with_suffix(".d").read_text().replace("\\", "/")
    assert "/interop/javascript/" not in inputs and "worker.mjs" not in inputs
    if "--no-default-features" in features:
        assert "/vela-core/src/program/script.rs" in inputs and "/vela-stdlib/src/value/mod.rs" in inputs
        for path in (
            "vela-core/src/audio/", "vela-core/src/render/", "vela-core/src/scene/",
            "vela-core/src/runtime/numeric/samples.rs", "vela-core/src/runtime/callbacks.rs",
            "vela-core/src/delivery/media/encode.rs", "vela-core/src/delivery/media/player.rs",
            "vela-stdlib/src/space3d/",
        ):
            assert path not in inputs, path
        # Keep the list positive. A new DSP file must fail the gate even
        # if its name is unknown to this test.
        audio = {x.split("/vela-stdlib/src/audio/")[-1] for x in inputs.split()
                 if "/vela-stdlib/src/audio/" in x}
        assert audio == {"mod.rs", "observe.rs", "record.rs"}, audio
        assert "vela-stdlib/src/vector/svg/encoding.rs" in inputs
        assert "vela-stdlib/src/binding/registry.rs" in inputs
    else:
        for path in ("space3d/model/mod.rs", "space3d/scene/mod.rs",
                     "space3d/primitives/mod.rs", "space3d/projection/output.rs",
                     "audio/schedule.rs", "audio/mix.rs"):
            assert "vela-stdlib/src/" + path in inputs, path
    return shutil.copy2(binary, destination)


def verify(directory):
    # Select this package alone so another workspace member cannot unify features.
    off = "--no-default-features"
    tree = cargo("tree", off, "--edges", "normal,build", "--prefix", "none")
    packages = {line.split()[0] for line in tree.splitlines() if line.strip()}
    backends = {"rustfft", "resvg", "usvg", "tiny-skia", "fontdb", "png"}
    assert "vela-core" in packages and not packages & backends, packages & backends
    # The ordinary media host must be usable without the optional spectral reader.
    cargo("check", off, "--features", "media")
    small = build(directory / "script", off)
    symbols = subprocess.check_output(["nm", "-j", small], text=True)
    full = build(directory / "full")
    reference = subprocess.check_output(["nm", "-j", full], text=True)
    assert "vela_core" in symbols and "vela_core" in reference
    # Look for the algorithms. Common program metadata can still name their types.
    for probe in ("space3d6frames7visible", "audio3mix6render", "audio3dsp5noise"):
        assert probe in reference, ("check the current symbol spelling", probe)
    for name in ("rustfft", "resvg", "tiny_skia", "usvg", "fontdb", "_3png",
                 "vela_core7session9scheduler", "vela_core6render6raster",
                 "space3d6frames7visible", "projection6output4draw",
                 "space3d8encoding15authored_static", "audio3dsp4blep", "audio3dsp5noise",
                 "audio6events12sample_event", "audio8schedule12sample_event",
                 "audio3mix6render"):
        assert name not in symbols, name

    def run(binary, *args, status=0):
        result = subprocess.run(
            [binary, *args], cwd=directory, capture_output=True,
            env=dict(os.environ, PATH=""),
        )
        assert result.returncode == status, (args, result.stderr)
        return result

    # Even an unused binding must fail before any module initializer runs.
    (directory / "lib.mjs").write_text(
        'import {writeFileSync} from "node:fs";writeFileSync("ran","yes");export function f(){}'
    )
    (directory / "legacy.vela").write_text('vela! 0.9;import {f} from "./lib.mjs";svg!;')
    for binary in (small, full):
        for command in ("check", "build", "export"):
            assert b"--node" not in run(binary, command, "--help").stdout
        result = run(binary, "check", "legacy.vela", "--json-errors", status=1)
        assert json.loads(result.stderr)["code"] == "E_IMPORT_PATH"
        run(binary, "check", "legacy.vela", "--node", "node", status=2)
        assert not (directory / "ran").exists()

    (directory / "helper.vela").write_text("vela! 0.9;export function twice(x){return x+x;}")
    (directory / "main.vela").write_text(
        'vela! 0.9;import {println} from "std:io";import {twice} from helper;'
        'export function main(args){println(twice(args.length));return args.length;}'
    )
    assert run(small, "run", "main.vela", "--", "a", "b", status=2).stdout == b"4\n"
    # Both hosts must accept units from the other one and produce identical archives.
    for compiler, name in [(small, "main"), (full, "helper")]:
        run(compiler, "build", "--unit", name + ".vela", "-o", name + ".vprog")
        run(compiler, "build", "main.vela", "-o", name + "-direct.vprog")
    for source in directory.glob("*.vela"):
        source.unlink()
    for linker, runner in [(small, full), (full, small)]:
        run(linker, "link", "main.vprog", "helper.vprog", "-o", "app.vprog")
        archive = (directory / "app.vprog").read_bytes()
        for direct in directory.glob("*-direct.vprog"):
            assert archive == direct.read_bytes()
        assert run(runner, "run", "app.vprog", "--", "a", "b", status=2).stdout == b"4\n"

    # Decimal-grid compaction is an ordinary 2D operation. Its encoder
    # must not pull the projector into the script binary.
    (directory / "grid.vela").write_text(
        'vela! 0.9; svg! "0 0 800 600" {'
        'path! "M600.1 350.25L620.1 350.25L620.1 370.25L600.1 370.25Z";}'
    )
    for cli in (small, full):
        run(cli, "export", "grid.vela", "--no-cache", "-O1", "--optimize-2d",
            "-o", cli.name + ".svg")
    grid = (directory / "script.svg").read_bytes()
    assert grid == (directory / "full.svg").read_bytes()
    assert b'M600.1 350.25h20v20h-20Z' in grid
    # The compiler can preserve media recipes for a different host. A
    # missing provider must fail at execution without falling back to XML.
    for compiler, name, program in [
        (full, "box", 'import * as d3 from "std:3d";svg! {'
                      'emit! $(d3.scene({eye:[4,4,10]},[d3.mesh(d3.box(1,2,3),{})]));}'),
        (small, "pcm", 'svg! {sound! $({sampleRate:48000,channels:1,frames:1,read:(s,n)=>[]});}'),
    ]:
        (directory / (name + ".vela")).write_text("vela! 0.9;" + program)
        if name == "box":
            # Only the spatial build registers std:3d.
            result = run(small, "build", "box.vela", "--json-errors", "-o", "box.vprog", status=1)
            assert json.loads(result.stderr)["code"] == "E_IMPORT_NOT_FOUND"
            assert not (directory / "box.vprog").exists()
        run(compiler, "build", name + ".vela", "-o", name + ".vprog")
        (directory / (name + ".vela")).unlink()
        result = run(small, "export", name + ".vprog", "--no-imports",
                     "--json-errors", "-o", name + ".svg", status=1)
        assert json.loads(result.stderr)["code"] == "E_UNSUPPORTED"
        assert not (directory / (name + ".svg")).exists()
        if name == "box":
            run(full, "export", "box.vprog", "-o", "box.svg")

    (directory / "tone.vela").write_text(
        'vela! 0.9;import {mdct,pcm} from "std:audio";'
        'const v=mdct([[48000,4,3],[1,-36,[[-6,[0,1,2,0,-1]]]]]);'
        'svg! "0 0 8 8" { sound! $(pcm(9/sampleRate,v)) track=7; }'
    )
    run(small, "build", "tone.vela", "-o", "tone.vprog")
    (directory / "tone.vela").unlink()
    result = run(small, "export", "tone.vprog", "-o", "tone.wav", "--json-errors", status=1)
    assert json.loads(result.stderr)["code"] == "E_UNSUPPORTED"
    assert not (directory / "tone.wav").exists()
    run(full, "export", "tone.vprog", "-o", "tone.wav")
    assert (directory / "tone.wav").read_bytes().startswith(b"RIFF")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        verify(Path(tmp))
