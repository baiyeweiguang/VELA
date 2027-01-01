"""Map SVG elements to their original VELA source without executing the work."""

from __future__ import annotations

import json
from pathlib import Path

from .. import _core
from ..common.errors import VelaError


def locate(svg: Path, manifest: Path | None = None, *, element_id=None, index=None, path=()):
    """Resolve a zero-based element path relative to an ID, preorder index or root."""
    try:
        return json.loads(_core.locate(svg, manifest, element_id, index, list(path)))
    except (OSError, OverflowError, TypeError, ValueError) as exc:
        raise VelaError(0, str(exc), "E_LOCATE") from None
