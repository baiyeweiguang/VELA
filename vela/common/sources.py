"""Keep VM offsets integral, translate to local Unicode positions at API boundaries."""

from __future__ import annotations

import hashlib
import json
import re
from bisect import bisect_right
from dataclasses import dataclass
from functools import cached_property


@dataclass
class Source:
    name: str
    text: str
    base: int = 0
    via: int | None = None

    @cached_property
    def starts(self):
        return [0] + [m.end() for m in re.finditer(r"\r\n?|\n", self.text)]

    def position(self, offset):
        line = bisect_right(self.starts, offset)
        return {
            "file": self.name,
            "line": line,
            "column": offset - self.starts[line - 1] + 1,
            "offset": offset,
        }


class Sources:
    def __init__(self, name, text):
        self.files = [Source(name, text)]
        self.bases = [0]

    def add(self, name, text, via):
        last = self.files[-1]
        # EOF and the first character of the next file have distinct locations.
        src = Source(name, text, last.base + len(last.text) + 1, via)
        self.files.append(src)
        self.bases.append(src.base)
        return src

    def lookup(self, at):
        return self.files[bisect_right(self.bases, at) - 1]

    def position(self, at):
        src = self.lookup(at)
        return src.position(at - src.base)

    def trace(self, at, calls):
        return {
            **self.position(at),
            "calls": [{"name": name, **self.position(pos)} for name, pos in calls],
        }

    def attach(self, error):
        if error.sources is None:
            error.sources = self
            error.source_file = self.lookup(error.offset)
            error.file = error.source_file.name
            error.offset -= error.source_file.base
        return error

    def manifest(self, names, **resources):
        records = [
            {"path": name, "sha256": hashlib.sha256(src.text.encode()).hexdigest()}
            for name, src in zip(names, self.files)
        ]
        report = {"sources": records, **{k: list(v) for k, v in resources.items() if v}}
        # Keep the existing digest for projects containing only VELA sources.
        data = json.dumps(report if len(report) > 1 else records, separators=(",", ":")).encode()
        return {**report, "project_sha256": hashlib.sha256(data).hexdigest()}
