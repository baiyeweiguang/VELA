"""Capture first-frame reference hashes and legacy block locations."""
import hashlib
import argparse
import json
from pathlib import Path
import subprocess
import sys


def digest(data):
    return hashlib.sha256(data).hexdigest()


def capture(cli, folder, paths):
    result = {}
    for path in paths:
        source = path.read_bytes()
        row = result[str(path)] = dict(source=digest(source), blocks=[
            [i, line.index("!space3d") + 1]
            for i, line in enumerate(source.decode().splitlines(), 1) if "!space3d" in line])
        for ext in ("svg", "png"):
            out = folder / (path.stem + "-" + row["source"][:10] + "." + ext)
            p = subprocess.run([cli, "export", path, "--start", "0", "--no-cache", "-o", out],
                               capture_output=True)
            row[ext] = digest(out.read_bytes()) if not p.returncode else dict(error=p.stderr.decode())
        print(path, file=sys.stderr, flush=True)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--compare", action="store_true")
    args = parser.parse_args()
    folder = args.directory
    folder.mkdir()
    reference = json.loads(Path(__file__).with_name("legacy.json").read_text())
    paths = list(map(Path, reference))
    result = capture(args.cli, folder, paths)
    print(json.dumps(result, indent=2))
    if args.compare:
        failures = []
        for path, row in result.items():
            if row["blocks"]:
                failures.append(f"{path}: legacy blocks remain at {row['blocks']}")
            for ext in ("svg", "png"):
                if row[ext] != reference[path][ext]:
                    failures.append(f"{path}: {ext} mismatch")
        if failures:
            sys.exit("\n".join(failures))
