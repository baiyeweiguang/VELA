"""Link the public header and an isolated copy of the C SDK on macOS/Linux."""
from pathlib import Path
import shutil
import subprocess
import sys


def compile_host(library, work):
    sdk = Path(__file__).resolve().parents[2] / "crates" / "vela-c"
    for src in [sdk / "include/vela.h", sdk / "tests/host.c", sdk / "examples/add.c", library]:
        shutil.copy2(src, work)
    rpath = "@loader_path" if sys.platform == "darwin" else "$ORIGIN"
    for name in ("host", "add"):
        subprocess.run(["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
                        name + ".c", "-L.", "-lvela_c", "-Wl,-rpath," + rpath,
                        "-o", name], cwd=work, check=True)
    return work / "host"


def run_host(host, root, ext, **flags):
    # The benchmark and stress switches bypass the test suite. Never inherit them.
    env = {"HOME": str(host.parent), "PATH": "/nonexistent", **flags}
    if not flags:
        example = subprocess.run([host.parent / "add", root / ("extern." + ext)],
                                 env=env, cwd=host.parent, capture_output=True, check=True)
        if example.stdout != b"42\n42\n7\n":
            raise AssertionError(example)
    return subprocess.run([host, root, ext], env=env, cwd=host.parent, check=True,
                          stdout=subprocess.PIPE, text=True).stdout
