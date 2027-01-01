"""Build from temporary sources, leaving only standalone archives."""
import argparse
import base64
import zlib
from pathlib import Path
import shutil
import subprocess
import tempfile


def prepare(cli, out):
    out.mkdir(parents=True, exist_ok=True)
    if any(out.iterdir()):
        raise ValueError("choose an empty destination")
    src = Path(__file__).resolve().parent / "src"
    with tempfile.TemporaryDirectory() as tmp:
        root = shutil.copytree(src, Path(tmp) / "src")
        for path in sorted(root.glob("*.vela")):
            if path.stem in {"a", "b"}:
                continue
            dst = out / path.with_suffix(".vprog").name
            if path.stem == "changing":
                result = subprocess.run([cli, "build", path, "-o", dst], capture_output=True)
                if not result.returncode or b"E_STAGE_EFFECT" not in result.stderr or dst.exists():
                    raise AssertionError(result)
                continue
            subprocess.run([cli, "build", path, "-o", dst], check=True)
            payload = zlib.decompress(base64.b64decode(dst.read_bytes().splitlines()[1]))
            if str(root).encode() in payload:
                raise ValueError(f"local path in {dst}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    prepare(args.cli.resolve(), args.out.resolve())
