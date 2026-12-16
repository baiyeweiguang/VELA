"""Write standalone media from a single compilation. Never re-run user code."""

from __future__ import annotations

import hashlib
import json
import math
import os
import struct
import wave
from array import array
from contextlib import contextmanager
from dataclasses import asdict, dataclass
from io import BytesIO
from pathlib import Path
from tempfile import NamedTemporaryFile
from typing import TYPE_CHECKING

from ..audio.core.events import frame_at
from ..common.errors import VelaError
from ..vm.runtime import Limits, budget_error
from .player import player_html, validate_svg

if TYPE_CHECKING:
    from .compile import CompiledMedia


@dataclass(frozen=True)
class ExportReport:
    format: str
    files: dict
    start: float
    duration: float | None
    requested_duration: float | None
    audio_frames: int
    sample_rate: int | None
    diagnostics: tuple[str, ...] = ()


@dataclass(frozen=True)
class _Clip:
    start: float
    duration: float | None
    frames: int
    rate: int | None
    pcm: memoryview  # Interleaved float32 prefix. Any missing tail is silence.
    diagnostics: tuple[str, ...] = ()


def _check(media, key, amount):
    limit = media.manifest.get("limits", {}).get(key, getattr(Limits, key))
    if amount > limit:
        raise budget_error(0, key, amount, limit)


def _seconds(value, name):
    if type(value) not in (int, float) or not 0 <= value <= 3.4e38:
        raise VelaError(0, f"{name} must be a finite nonnegative time in seconds", "E_EXPORT_TIME")
    return float(value)


def _clip(media, start, duration, target):
    start = _seconds(start, "start")
    audio = media.audio
    rate = audio.sample_rate if audio else media.manifest.get("audio", {}).get("sample_rate", 48000)
    frames = audio.frames if audio else 0
    pcm = memoryview(audio.pcm if audio else b"")
    end = frames / rate
    if target == "assets":
        length = max(end, media.timing.end or 0) if media.timing.kind in ("static", "finite") else None
        return _Clip(0, length, frames, rate if audio else None, pcm)
    if duration is not None:
        duration = _seconds(duration, "duration")
        end = _seconds(start + duration, "start + duration")
    elif target == "wav":
        if not frames:
            raise VelaError(0, "Specify duration to export a silent WAV from a work without audio", "E_EXPORT_TIME")
    elif media.timing.kind in ("indefinite", "unknown"):
        raise VelaError(0, "Specify duration to export an animation with infinite or unknown length to HTML", "E_EXPORT_TIME")
    else:
        end = _seconds(max(end, media.timing.end or 0), "end")
        if not end and not audio and media.timing.kind == "static":
            return _Clip(start, 0, 0, None, pcm)
    if end <= start:
        raise VelaError(0, "Export duration must be positive", "E_EXPORT_TIME")
    if not audio and target != "wav":
        return _Clip(start, duration if duration is not None else end - start, 0, None, pcm)

    # Add decimal times exactly before rounding to the original sample grid.
    # At 44.1 kHz, .004 + .051 must land on the same half-frame as .055.
    if end * rate >= 2**53:
        raise VelaError(0, "Export time exceeds the exact sample frame range", "E_EXPORT_TIME")
    first = frame_at(start, rate)
    last = frame_at(start, rate, offset=duration) if duration is not None else frame_at(end, rate)
    count = last - first
    if count <= 0:
        raise VelaError(0, "The export interval is shorter than one audio frame", "E_EXPORT_TIME")
    _check(media, "audio_frames", count)
    data = pcm[first * 8:last * 8]
    diagnostics = []
    if last < frames:
        diagnostics.append(f"Trimmed {frames - last} trailing frames")
    if len(data) < count * 8:
        diagnostics.append(f"Padded the end with {count - len(data) // 8} silent frames")
    return _Clip(start, count / rate, count, rate, data, tuple(diagnostics))


def _wave(media, clip, other_bytes=0, store=None):
    size = clip.frames * 4
    _check(media, "export_bytes", other_bytes + 44 + size)
    if size > 0xFFFFFFFF - 36:
        raise VelaError(0, "WAV exceeds the RIFF size limit", "E_BUDGET")
    buf = BytesIO()
    with wave.open(buf, "wb") as stream:
        stream.setparams((2, 2, clip.rate, clip.frames, "NONE", "not compressed"))
        for i in range(0, len(clip.pcm), 65536):
            chunk = clip.pcm[i:i + 65536]
            if store:
                key = hashlib.sha256(b"wav16" + chunk).hexdigest()
                cached = store.product(key)
                if cached:
                    stream.writeframesraw(cached[0])
                    continue
            samples = struct.iter_unpack("<f", chunk)
            converted = array("h", (
                max(-32768, min(32767, math.floor(x * 32768 + .5))) for x, in samples
            ))
            stream.writeframesraw(converted)
            if store:
                store.put(key, "wav", key, converted.tobytes(), None)
        remaining = size - len(clip.pcm) // 2
        while remaining:
            n = min(remaining, 65536)
            stream.writeframesraw(bytes(n))
            remaining -= n
    return buf.getvalue()


def publish_files(files, details=None):
    with staged_files() as stage:
        for kind, (path, data) in files.items():
            stage(kind, path, data, details[kind] if details is not None else None)


@contextmanager
def staged_files():
    """Stage outputs incrementally before replacing any. Report a partial rename explicitly."""
    staged = {}
    written = {}

    def stage(kind, path, data, details=None):
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.is_dir():
            raise IsADirectoryError(str(path))
        with NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
            staged[kind] = Path(tmp.name), path, details or _details(path, data)
            tmp.write(data)

    try:
        yield stage
        for kind, (tmp, path, details) in staged.items():
            os.replace(tmp, path)
            written[kind] = details
    except OSError as error:
        partial = ". Files already written: " + ", ".join(f["path"] for f in written.values()) if written else ""
        exc = VelaError(0, f"Export failed ({error}){partial}", "E_EXPORT_IO")
        exc.details["written"] = written
        raise exc from error
    finally:
        for tmp, _, _ in staged.values():
            tmp.unlink(missing_ok=True)


def _details(path, data):
    return {"path": str(path), "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def export_files(media, fmt, path, *, start=0, duration=None, manifest_path=None, manifest_stream=None,
                 store=None, mapping=None):
    """Encode and stage a complete export, including the optional CLI manifest."""
    if fmt == "html":
        size = validate_svg(media.svg, media.manifest.get("opaque"))
    clip = _clip(media, start, duration, fmt)
    if fmt == "assets":
        files = {"svg": (Path(f"{path}.svg"), media.svg)}
        if media.audio:
            files["wav"] = (Path(f"{path}.wav"), _wave(media, clip, len(media.svg), store))
    elif fmt == "wav":
        files = {"wav": (Path(path), _wave(media, clip))}
    elif fmt == "html":
        data = player_html(media.svg, size, clip, lambda n: _check(media, "export_bytes", n))
        files = {"html": (Path(path), data)}
    else:
        raise ValueError("Export format must be assets, wav or html")
    details = {kind: _details(*entry) for kind, entry in files.items()}
    result = ExportReport(fmt, details, clip.start, clip.duration, duration,
                          clip.frames, clip.rate, clip.diagnostics)
    if manifest_path or manifest_stream is not None:
        payload = {**media.manifest, "export": asdict(result)}
        manifest = json.dumps(payload, indent=2, ensure_ascii=False).encode("utf-8")
        if manifest_path:
            files["manifest"] = Path(manifest_path), manifest
            details = {**details, "manifest": _details(*files["manifest"])}
    total = sum(len(data) for _, data in files.values())
    if manifest_stream is not None:
        total += len(manifest)
    _check(media, "export_bytes", total)
    if mapping is not None:
        # A project map is internal build data. Stage it alongside the outputs
        # without listing it as a deliverable or charging it to export_bytes.
        files["source_map"] = mapping
        details = {**details, "source_map": _details(*mapping)}
    publish_files(files, details)
    if manifest_stream is not None:
        manifest_stream.write(manifest)
    return result


def export_assets(media: CompiledMedia, path) -> ExportReport:
    """Append .svg and, for a work with sound, .wav to the supplied prefix."""
    return export_files(media, "assets", path)


def export_wav(media: CompiledMedia, path, *, start=0, duration=None) -> ExportReport:
    """Write stereo PCM16. Without duration, continue to the end of the mix."""
    return export_files(media, "wav", path, start=start, duration=duration)


def export_html(media: CompiledMedia, path, *, start=0, duration=None) -> ExportReport:
    """Write one offline player with a seekable SVG and the selected mix."""
    return export_files(media, "html", path, start=start, duration=duration)
