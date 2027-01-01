"""Shared native scene programs. Each handle pins one immutable revision."""
import json
from fractions import Fraction


class Revision:
    """An immutable result of Compiler.compile(target="program")."""

    def __init__(self, entry, handle):
        self.entry = entry
        self._program = handle

    @property
    def compile_stats(self):
        """Frontend work for this revision, independent of frame evaluations."""
        return json.loads(self._program.compile_stats())

    def revise(self, source=None, *, patch=None):
        """Replace the entry or apply a list of edits in baseline UTF-8 byte offsets."""
        if (patch is None) == (source is None):
            raise ValueError("Provide either source or patch")
        if patch is None:
            patch = [{"path": self.entry, "replace": source}]
        return Revision(self.entry, self._program.revise(json.dumps(patch)))

    def evaluate(self, kind="frame", *, at=0, duration=None, viewport=None, roi=None, bindings=None, state=None, camera=None, rgba=None, object=None, expect=None):
        """Return (bytes, evidence). Frames and verify colors use premultiplied RGBA8."""
        t = Fraction(*at) if isinstance(at, (list, tuple)) else Fraction(str(at))
        q = {"kind": kind, "at": [t.numerator, t.denominator]}
        for name, values in (("state", state), ("camera", camera)):
            if values is not None:
                if not isinstance(values, dict):
                    raise TypeError(f"{name} must be a JSON object")
                q[name] = values
        if duration is not None:
            d = Fraction(*duration) if isinstance(duration, (list, tuple)) else Fraction(str(duration))
            q["duration"] = [d.numerator, d.denominator]
        if expect is not None:
            q["expect"] = expect
        if object is not None:
            q["object"] = object
            if viewport is not None:
                q["viewport_px"] = viewport
            if roi is not None:
                raise ValueError("Object observations cover the full scene")
        elif kind in ("svg", "wav"):
            if viewport is not None:
                q["viewport_px"] = viewport
            if roi is not None:
                raise ValueError("SVG covers the full scene and WAV has no pixel region")
        elif viewport is None:
            raise ValueError("Pass viewport=(width, height)")
        else:
            q.update(viewport_px=viewport, roi_px=roi)
        if kind == "verify":
            q["rgba"] = rgba
        elif rgba is not None:
            raise ValueError("Only verify accepts rgba")
        if kind in ("svg", "png", "wav"):
            q.update(kind="export", format=kind)
        info, data = self._program.evaluate(json.dumps(bindings or {}, allow_nan=False), json.dumps(q, allow_nan=False))
        return data, json.loads(info)
