"""Native encoding followed by staged publication of the requested files."""

from __future__ import annotations

import hashlib
import json
import os
from dataclasses import asdict, dataclass
from pathlib import Path
from tempfile import NamedTemporaryFile

from .. import _core
from .._binding import invoke
from ..common.errors import VelaError
from ..vm.runtime import Limits, budget_error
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


def _check(media, key, amount):
    limit = media.manifest.get("limits", {}).get(key, getattr(Limits, key))
    if amount > limit:
        raise budget_error(0, key, amount, limit)


def _seconds(value, name):
    if type(value) not in (int, float) or not 0 <= value <= 3.4e38:
        raise VelaError(0, f"{name} must be a finite nonnegative time in seconds", "E_EXPORT_TIME")
    return float(value)


def _publish(files, details):
    """Stage all files before replacing any. Report a partial rename explicitly."""
    staged = {}
    written = {}
    try:
        for kind, (path, data) in files.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            if path.is_dir():
                raise IsADirectoryError(str(path))
            with NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
                staged[kind] = Path(tmp.name)
                tmp.write(data)
        for kind, (path, _) in files.items():
            os.replace(staged[kind], path)
            written[kind] = details[kind]
    except OSError as error:
        partial = ". Files already written: " + ", ".join(f["path"] for f in written.values()) if written else ""
        exc = VelaError(0, f"Export failed ({error}){partial}", "E_EXPORT_IO")
        exc.details["written"] = written
        raise exc from error
    finally:
        for tmp in staged.values():
            tmp.unlink(missing_ok=True)


def _details(path, data):
    return {"path": str(path), "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def _export(media, fmt, path, *, start=0, duration=None):
    """Encode all requested files and verify the combined output budget."""
    if fmt == "html" and media.manifest.get("opaque"):
        raise VelaError(0, "The HTML player does not support unstructured SVG or external stylesheets. "
                           "Export the original assets instead", "E_EXPORT_UNSUPPORTED")
    audio = media.audio
    rate = audio.sample_rate if audio else media.manifest.get("audio", {}).get("sample_rate", 48000)
    encoded, report = invoke(_core.encode, media.svg, audio.pcm if audio else b"", rate,
                             json.dumps(asdict(media.timing)), json.dumps(media.manifest.get("limits", {})),
                             fmt, _seconds(start, "start"),
                             _seconds(duration, "duration") if duration is not None else None)
    files = {}
    if fmt == "assets":
        files["svg"] = Path(f"{path}.svg"), media.svg
        if encoded:
            files["wav"] = Path(f"{path}.wav"), encoded
    else:
        files[fmt] = Path(path), encoded
    _check(media, "export_bytes", sum(len(data) for _, data in files.values()))
    details = {kind: _details(*entry) for kind, entry in files.items()}
    info = json.loads(report)
    if media._delivery is not None:
        checks = invoke(media._delivery.verify, media.svg if "svg" in files else None,
                        encoded if "wav" in files else None)
        info["diagnostics"].extend(checks)
    info.update(files=details, diagnostics=tuple(info["diagnostics"]))
    result = ExportReport(**info)
    _publish(files, details)
    return result


def export_assets(media: CompiledMedia, path) -> ExportReport:
    """Append .svg and, for a work with sound, .wav to the supplied prefix."""
    return _export(media, "assets", path)


def export_wav(media: CompiledMedia, path, *, start=0, duration=None) -> ExportReport:
    """Write stereo PCM16. Without duration, continue to the end of the mix."""
    return _export(media, "wav", path, start=start, duration=duration)


def export_html(media: CompiledMedia, path, *, start=0, duration=None) -> ExportReport:
    """Write one offline player with a seekable SVG and the selected mix."""
    return _export(media, "html", path, start=start, duration=duration)
