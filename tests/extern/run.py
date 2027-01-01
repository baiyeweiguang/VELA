"""Check the CLI boundary and run each SDK against the very same artifacts."""
import argparse
import hashlib
import json
from pathlib import Path
import shlex
import subprocess
import tempfile

from prepare import prepare
from c_host import compile_host, run_host


def check_cli(cli, tmp, src, packages):
    def invoke(args, error=None):
        result = subprocess.run(
            [cli, *args, "--json-errors"], cwd=tmp, env={"PATH": str(tmp), "HOME": str(tmp)},
            text=True, capture_output=True,
        )
        if result.returncode != int(error is not None):
            raise AssertionError(result)
        if error:
            diagnostic = json.loads(result.stderr)
            if diagnostic["code"] != error:
                raise AssertionError(result)
            return diagnostic
        return result.stdout

    for root, ext in [(src, "vela"), (packages, "vprog")]:
        if invoke(["run", root / f"plain.{ext}"]) != "42\n42\n7\n":
            raise AssertionError(f"wrong plain output from {ext}")
        failure = invoke(["run", root / f"extern.{ext}"], "E_BINDING")
        if (failure["line"], failure["column"]) != (3, 1) or "add" not in failure["message"]:
            raise AssertionError(failure)
    old = tmp / "old.vela"
    old.write_text('vela! 0.9; import {f} from "./lib.mjs"; svg! data-x=$(f());')
    invoke(["build", old, "-o", tmp / "old.vprog"], "E_IMPORT_PATH")
    print("CLI without host runtimes passed", flush=True)


def manifest(root):
    return {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(root.iterdir())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("--c-sdk", type=Path, help="path to libvela_c.dylib or libvela_c.so")
    parser.add_argument("--runner", action="append", default=[],
                        help="SDK test command, quoted as one argument, repeat per SDK")
    args = parser.parse_args()
    cli = args.cli.resolve()
    src = Path(__file__).resolve().parent / "src"
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        packages = tmp / "offline"
        prepare(cli, packages)
        check_cli(cli, tmp, src, packages)
        hashes = manifest(packages)
        print(json.dumps(hashes), flush=True)
        commands = [shlex.split(cmd) for cmd in args.runner]
        if args.c_sdk:
            host = compile_host(args.c_sdk, tmp)
            commands.insert(0, [host])
        for cmd in commands:
            for root, ext in [(src, "vela"), (packages, "vprog")]:
                print(cmd, ext, flush=True)
                if args.c_sdk and cmd == [host]:
                    print(run_host(host, root, ext), end="", flush=True)
                else:
                    subprocess.run([*cmd, root, ext], check=True)
                if manifest(packages) != hashes:
                    raise AssertionError(f"{cmd} modified the shared packages")


if __name__ == "__main__":
    main()
