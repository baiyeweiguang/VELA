"""Compiler identity for output manifests and reproducible evaluations."""

import hashlib
import platform
import subprocess
from pathlib import Path

from .. import _core

VERSION = "0.7"
BACKEND = "vela-rust/" + _core.VERSION

PACKAGE = Path(__file__).resolve().parents[1]
ROOT = PACKAGE.parent


def provenance():
    digest = hashlib.sha256(b"".join(
        path.relative_to(PACKAGE).as_posix().encode() + b"\0" + path.read_bytes()
        for path in sorted(PACKAGE.rglob("*")) if path.suffix in (".py", ".pyd", ".so") and path.is_file()
    )).hexdigest()
    try:

        def git(*args):
            return (
                subprocess.check_output(["git", *args], cwd=ROOT, stderr=subprocess.DEVNULL)
                .decode()
                .strip()
            )

        commit = (
            git("log", "-1", "--format=%H", "--", "vela")
            if not git("status", "--porcelain", "--", "vela")
            else None
        )
    except (OSError, subprocess.CalledProcessError):
        commit = None
    return {
        "compiler_commit": commit,
        "compiler_sha256": digest,
        "syntax": VERSION,
        "backend": BACKEND,
        "platform": platform.platform(),
    }
