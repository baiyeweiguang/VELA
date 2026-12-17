"""Per-entry, bounded storage. Publish the dependency index after all objects."""

from __future__ import annotations

import hashlib
import json
import os
import platform
import re
import sys
from collections import Counter
from pathlib import Path
from tempfile import NamedTemporaryFile

# Change this revision when the interpreter, input fingerprints or codecs change.
ABI = ["vela-incremental-10", sys.implementation.cache_tag, platform.python_version(),
       sys.byteorder, sys.platform, platform.machine()]
MAX_OBJECT = 64 << 20
MAX_CACHE = 256 << 20
MAX_INDEX = 16 << 20
MAX_KEYS = 8192
HISTORY = 8
OBJECT_ID = re.compile("[0-9a-f]{64}")


def encode(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":")).encode("ascii")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def fingerprint(value):
    return digest(encode(value))


def atomic(path, data):
    with NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        try:
            tmp.write(data)
            tmp.close()
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)


def checked(path, limit, expected=None):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > limit:
        raise ValueError("invalid cache object")
    with path.open("rb") as f:
        data = f.read(limit + 1)
    if expected is None:
        checksum, _, data = data.partition(b"\n")
        expected = checksum.decode("ascii")
    if len(data) > limit or digest(data) != expected:
        raise ValueError("damaged cache object")
    return data


def read_index(path):
    """Use only a verified index to identify objects owned by this entry."""
    try:
        abi, graph = json.loads(checked(path, MAX_INDEX))
        if (isinstance(abi, list) and abi and abi[0].startswith("vela-incremental-")
                and isinstance(graph, dict) and len(graph) <= MAX_KEYS
                and all(OBJECT_ID.fullmatch(r["out"]) for rows in graph.values() for r in rows)):
            return abi, graph
    except (OSError, ValueError, TypeError, KeyError, AttributeError, RecursionError):
        pass
    return None, {}


def object_names(graph):
    return {row["out"] for rows in graph.values() for row in rows}


class Store:
    """Each query keeps a short history for edits and undo, ordered by last use.

    Objects are data, never executable code. A missing or corrupt object is a
    miss, including if another writer retired it since we opened the index.
    """

    def __init__(self, directory, *, read_only=False):
        self.root = Path(directory)
        self.read_only = read_only
        self.index = self.root / "dep-graph.bin"
        self.objects = self.root / "objects"
        self.stats = Counter()
        abi, graph = read_index(self.index)
        self.previous = object_names(graph)
        self.graph = graph if abi == ABI and not self.objects.is_symlink() else {}
        self.pending = {}
        self.bytes = 0

    def candidates(self, key):
        return self.graph.get(key, ())

    def get(self, key, row):
        data = self.pending.get(row["out"])
        if data is None:
            try:
                data = checked(self.objects / row["out"], MAX_OBJECT, row["out"])
            except (OSError, ValueError):
                self.stats["invalid"] += 1
                return None
            self.stats["read_bytes"] += len(data)
        rows = self.graph.pop(key)
        rows.remove(row)
        self.graph[key] = [row, *rows]
        self.stats[row["kind"] + "_hits"] += 1
        return data

    def put(self, key, kind, inputs, data, meta, reads=()):
        if self.read_only or len(data) > MAX_OBJECT or self.bytes + len(data) > MAX_CACHE:
            return
        out = digest(data)
        old = self.graph.pop(key, [])
        if old and old[0]["out"] == out:
            self.stats["unchanged"] += 1
        self.stats[kind + "_stores"] += 1
        if out not in self.pending:
            self.pending[out] = data
            self.bytes += len(data)
        row = {
            "kind": kind, "reads": list(reads), "inputs": inputs,
            "out": out, "meta": meta, "size": len(data),
        }
        history = [r for r in old if r["inputs"] != inputs or (
            isinstance(meta, dict) and meta.get("stream") != r["meta"].get("stream")
        )]
        self.graph[key] = [row, *history[:HISTORY - 1]]

    def product(self, key):
        # Pure byte transformations include all of their inputs in the key.
        for row in self.candidates(key):
            data = self.get(key, row)
            if data is not None:
                return data, row["meta"]
        return None

    def commit(self):
        if self.read_only:
            return
        live, graph, total = set(), {}, 0
        for key in reversed(self.graph):
            if len(graph) >= MAX_KEYS:
                break
            for row in self.graph[key]:
                cost = 0 if row["out"] in live else row["size"]
                if total + cost > MAX_CACHE:
                    continue
                total += cost
                live.add(row["out"])
                graph.setdefault(key, []).append(row)
        index = encode([ABI, dict(reversed(graph.items()))])
        if len(index) + 65 > MAX_INDEX:
            return
        try:
            self.objects.mkdir(parents=True, exist_ok=True)
            if self.objects.is_symlink():
                raise OSError("invalid cache directory")
            for name, data in self.pending.items():
                if name in live:
                    atomic(self.objects / name, data)
                    self.stats["written_bytes"] += len(data)
            atomic(self.index, digest(index).encode("ascii") + b"\n" + index)
            for name in self.previous - live:
                (self.objects / name).unlink(missing_ok=True)
        except OSError:
            self.stats["write_errors"] += 1
        finally:
            self.pending.clear()
            self.bytes = 0
