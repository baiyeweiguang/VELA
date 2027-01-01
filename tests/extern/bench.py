"""Record paired CLI observations and in-process direct-call controls as JSONL."""
import argparse
from collections import defaultdict
import hashlib
import json
import math
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from time import perf_counter_ns

from c_host import compile_host, run_host
from prepare import prepare

HERE = Path(__file__).resolve().parent
EXPECTED = "42\n42\n7\n"


def sample(label, case, iteration, ns, count, result):
    print(json.dumps(dict(label=label, case=case, iteration=iteration, elapsed_ns=ns,
                          count=count, result=result)), flush=True)


def cli_pair(tmp, binaries):
    src = tmp / "plain.vela"
    shutil.copy(HERE / "src" / src.name, src)
    pkg = tmp / "offline" / "plain.vprog"
    pkg.parent.mkdir()
    env = dict(PATH=str(tmp), HOME=str(tmp))
    subprocess.run([binaries[0][1], "build", src, "-o", pkg], env=env, check=True)
    for label, path in [*binaries, ("source", src), ("package", pkg)]:
        print(label, path, hashlib.sha256(path.read_bytes()).hexdigest(), file=sys.stderr)
    for case, args in [("startup", ["--version"]), ("script", ["run", src]),
                       ("package", ["run", pkg])]:
        for i in range(23):
            observations = []
            order = binaries if i % 2 == 0 else reversed(binaries)
            for label, cli in order:
                t = perf_counter_ns()
                proc = subprocess.run([cli, *args], text=True, capture_output=True,
                                      cwd=tmp, env=env, check=True)
                ns = perf_counter_ns() - t
                observations.append(proc.stdout)
                sample(label, case, i, ns, 1, proc.stdout)
            if observations[0] != observations[1] or not observations[0].strip():
                raise AssertionError(observations)
            if case != "startup" and observations[0] != EXPECTED:
                raise AssertionError(observations)


def direct(tmp):
    exe = tmp / "direct"
    subprocess.run(["cc", "-std=c11", "-O2", HERE / "direct.c", "-o", exe], check=True)
    for label, command in [("c", [exe]), ("python", [sys.executable, HERE / "direct.py"]),
                           ("javascript", ["node", HERE / "direct.mjs"])]:
        seen = defaultdict(int)
        result = subprocess.run(command, text=True, check=True, stdout=subprocess.PIPE)
        for line in result.stdout.splitlines():
            case, count, elapsed, total = line.split()
            count = int(count)
            expected = dict(scalar=3750000, closure=5000050000, xyz=1228900, pcm=9600100)
            if float(total) != expected[case] or count != (100 if case in ("xyz", "pcm") else 100000):
                raise AssertionError(line)
            sample(label, case, seen[case], int(elapsed), count, float(total))
            seen[case] += 1
        if len(seen) != 4 or set(seen.values()) != {23}:
            raise AssertionError(seen)


def sdk(tmp, cli, library, hosts):
    packages = tmp / "offline"
    prepare(cli, packages)
    for label in hosts:
        seen = defaultdict(int)
        if label == "c":
            host = compile_host(library, tmp)
            raw = run_host(host, HERE / "src", "vela", VELA_C_BENCH="1")
            stress = run_host(host, packages, "vprog", VELA_C_STRESS="1")
        else:
            runner = ["node", HERE / "sdk.js"] if label == "javascript" else [sys.executable, HERE / "sdk.py"]
            raw = subprocess.check_output([*runner, packages], text=True)
            stress = subprocess.check_output([*runner, packages, "stress"], text=True)
        print(label, stress.strip(), file=sys.stderr)
        for line in raw.splitlines():
            if label == "c":
                if not line.startswith("case="):
                    continue
                fields = dict(pair.split("=") for pair in line.split())
                case = fields["case"]
                if case.startswith("direct_"):
                    continue
                count, ns = int(fields["count"]), int(fields["ns"])
                if int(fields["i"]) + 3 != seen[case]:
                    raise AssertionError(line)
                # host.c asserts each result before returning a timing.
                result = {"scalar": 42, "closure": 42, "xyz": 12289, "pcm": 96001}[case]
            else:
                name, count, ns, result = line.split()
                count, ns, result = map(int, (count, ns, result))
                case = {("scalar", 42): "scalar", ("roundtrip", 42): "closure",
                        ("batch", 12289): "xyz", ("batch", 96001): "pcm"}[name, result]
            if count != (100 if case in ("xyz", "pcm") else 1000) or ns <= 0:
                raise AssertionError(line)
            sample(label + "-sdk", case, seen[case], ns, count, result)
            seen[case] += 1
        if len(seen) != 4 or set(seen.values()) != {23}:
            raise AssertionError(seen)


def summary(lines):
    groups = defaultdict(list)
    for line in lines:
        row = json.loads(line)
        if row["iteration"] >= 3:
            groups[row["label"], row["case"]].append(row["elapsed_ns"] / row["count"])
    for key, values in groups.items():
        values.sort()
        if len(values) != 20:
            raise ValueError(key)
        print(*key, "ns/op p50 p95", *(round(values[math.ceil(q * len(values)) - 1], 2)
                                       for q in (0.50, 0.95)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path, nargs="?")
    parser.add_argument("candidate", type=Path, nargs="?")
    parser.add_argument("--summary", type=argparse.FileType("r"))
    parser.add_argument("--sdk", action="append", choices=["javascript", "python", "c"])
    parser.add_argument("--c-sdk", type=Path)
    args = parser.parse_args()
    if args.summary:
        summary(args.summary)
        sys.exit()
    if args.sdk:
        if not args.baseline or args.candidate or ("c" in args.sdk and not args.c_sdk):
            parser.error("provide one CLI path and --c-sdk LIBRARY when measuring C")
        with tempfile.TemporaryDirectory() as tmp:
            sdk(Path(tmp), args.baseline.resolve(), args.c_sdk, args.sdk)
        sys.exit()
    if not args.baseline or not args.candidate:
        parser.error("provide baseline and candidate release executables")
    with tempfile.TemporaryDirectory() as tmp:
        cli_pair(Path(tmp), [("baseline", args.baseline.resolve()),
                             ("candidate", args.candidate.resolve())])
        direct(Path(tmp))
