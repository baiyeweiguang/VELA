"""Compare all spatial examples at two times with an independently frozen checkout."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import subprocess


def render(cli, root, path, dest, t, ext):
    target = dest / f"{t}.{ext}"
    dest.mkdir(exist_ok=True, parents=True)
    args = [cli, "export", path, "--start", str(t), "--no-cache", "-o", target]
    manifest = dest / f"{t}.json"
    if ext == "svg":
        args.extend(["--manifest", manifest])
    proc = subprocess.run(args, cwd=root, capture_output=True)
    if proc.returncode:
        return {"error": proc.stderr.decode()}
    info = {"sha256": hashlib.sha256(target.read_bytes()).hexdigest()}
    if ext == "svg":
        data = json.loads(manifest.read_text())
        origins = data["origins"]
        info.update(origins=len(origins), located=sum(bool(o.get("file")) and
                    o.get("line", 0) > 0 and o.get("column", 0) > 0 for o in origins),
                    random_calls=data["random_calls"])
    return info


def compare(path):
    src = (args.baseline / path).read_bytes()
    assert hashlib.sha256(src).hexdigest() == cases[path]["source"]
    for t in (0, 1):
        for ext in ("svg", "png"):
            old, new = [render(cli, root, path, args.output/path/side, t, ext)
                        for side, cli, root in (("old", args.legacy, args.baseline),
                                                ("new", args.candidate, Path.cwd()))]
            ok = ("sha256" in new and old == new and
                  (t or old["sha256"] == cases[path][ext]) and
                  (ext != "svg" or new["origins"] == new["located"] > 0))
            print(json.dumps(dict(path=path, time=t, ext=ext, ok=bool(ok), old=old, new=new)),
                  flush=True)
            if not ok:
                failures.append((path, t, ext))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("legacy", "candidate", "baseline", "output"):
        parser.add_argument(name, type=lambda s: Path(s).resolve())
    args = parser.parse_args()
    args.output.mkdir()
    cases = json.loads(Path(__file__).with_name("legacy.json").read_text())
    failures = []
    with ThreadPoolExecutor(3) as pool:
        list(pool.map(compare, cases))
    if failures:
        raise SystemExit(str(failures))
