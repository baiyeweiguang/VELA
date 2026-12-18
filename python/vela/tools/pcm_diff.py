"""Compare optional WAV sidecars by PCM format and interleaved samples."""

from __future__ import annotations

import hashlib
import stat
import struct
from itertools import zip_longest
from pathlib import Path

_BLOCK = 65536


def _read(stream, size):
    data = stream.read(size)
    if len(data) != size:
        raise ValueError("Truncated WAV file")
    return data


def _payload(stream, size, side):
    # Inspect RIFF chunks directly. wave.getnframes() rounds partial frames
    # down and wave.getsampwidth() rounds non-byte-aligned widths up.
    riff, length, kind = struct.unpack("<4sI4s", _read(stream, 12))
    if riff != b"RIFF" or kind != b"WAVE":
        raise ValueError("Expected a RIFF/WAVE file")
    end = length + 8
    if end > size:
        raise ValueError("Truncated WAV file")
    fmt = data = None
    while stream.tell() < end:
        name, length = struct.unpack("<4sI", _read(stream, 8))
        offset = stream.tell()
        if offset + length > end:
            raise ValueError("Invalid WAV chunk size")
        if name == b"fmt ":
            if fmt or length < 16:
                raise ValueError("Invalid WAV format chunk")
            fmt = struct.unpack("<HHIIHH", _read(stream, 16))
        elif name == b"data":
            if not fmt or data:
                raise ValueError("Expected one WAV data chunk after the format chunk")
            data = offset, length
        # Skip metadata and its optional alignment byte without buffering it.
        stream.seek(offset + length + length % 2)
    if not data:
        raise ValueError("Missing WAV data chunk")
    code, channels, rate, byte_rate, stride, bits = fmt
    if code != 1 or bits not in (8, 16, 24, 32):
        raise ValueError("Expected 8, 16, 24 or 32-bit integer PCM WAV")
    if not channels or not rate or stride != channels * (bits // 8) or byte_rate != rate * stride:
        raise ValueError("Invalid WAV sample format")
    offset, length = data
    if length % stride:
        raise ValueError("Incomplete PCM sample frame")
    side.update(sample_rate=rate, channels=channels, bits_per_sample=bits, frames=length // stride)
    stream.seek(offset)
    return length


def _blocks(path, side):
    try:
        info = path.stat()
        if not stat.S_ISREG(info.st_mode):
            raise ValueError("Expected a regular WAV file")
        with path.open("rb") as stream:
            remaining = _payload(stream, info.st_size, side)
            digest = hashlib.sha256()
            while remaining:
                block = _read(stream, min(remaining, _BLOCK))
                digest.update(block)
                remaining -= len(block)
                yield block
            side.update(status="ok", pcm_sha256=digest.hexdigest())
    except FileNotFoundError:
        side["status"] = "absent"
    except (OSError, ValueError) as exc:
        side.update(status="error", error=str(exc))


def compare_audio(left: Path, right: Path) -> dict:
    """Read both WAVs once. A missing or invalid pair cannot establish equality."""
    a, b = {"path": str(left)}, {"path": str(right)}
    first = None
    pairs = zip_longest(_blocks(left, a), _blocks(right, b), fillvalue=b"")
    for index, (x, y) in enumerate(pairs):
        if first is None and x != y:
            first = index * _BLOCK + next(i for i, (p, q) in enumerate(zip_longest(x, y)) if p != q)

    states = {a["status"], b["status"]}
    frame = None
    if "error" in states:
        status, equal = "error", None
    elif states == {"absent"}:
        status, equal = "absent", None
    elif "absent" in states:
        status, equal = "missing", False
    else:
        same_format = all(a[k] == b[k] for k in ("sample_rate", "channels", "bits_per_sample"))
        if same_format and first is not None:
            frame = first // (a["channels"] * (a["bits_per_sample"] // 8))
        equal = same_format and first is None
        status = "equal" if equal else "different"
    return dict(status=status, equal=equal, left=a, right=b, first_different_frame=frame)
