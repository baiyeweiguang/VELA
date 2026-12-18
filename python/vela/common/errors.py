"""Source-aware VELA diagnostics shared by all compilation stages."""

from .sources import Source


SNIPPET_LIMIT = 240
FRAME_LIMIT = 12


def _abbreviate(text, limit=160):
    if len(text) <= limit:
        return text
    return text[:limit // 2] + "…" + text[1 - limit // 2:]


class VelaError(ValueError):
    def __init__(self, offset: int, message: str, code: str = "E_PARSE"):
        super().__init__(message)
        self.offset = offset
        self.code = code
        self.details: dict = {}
        self.seed: int | None = None
        self.frame: int | None = None
        self.stack: tuple[tuple[str, int], ...] = ()
        self.origin: tuple[str, int] | None = None
        self.sources = self.source_file = self.file = None

    def diagnostic(self, source: str = "", filename="<input>") -> dict:
        src = self.source_file or Source(str(filename), source)
        lines = src.starts
        details = dict(self.details)

        def frames(key, items):
            # Retain the entry point and the failing end of deep call chains.
            if len(items) <= FRAME_LIMIT:
                return items
            n = FRAME_LIMIT // 2
            details[key + "_omitted"] = {"after": n, "count": len(items) - FRAME_LIMIT}
            return items[:n] + items[-n:]

        def location(at):
            if self.sources:
                return self.sources.position(at)
            position = src.position(at)
            position.pop("file")
            return position

        chain = []
        via = src.via
        while via is not None:
            chain.append(via)
            via = self.sources.lookup(via).via
        if chain:
            details["imports"] = [location(at) for at in frames("imports", chain[::-1])]
        calls = frames("calls", self.stack)
        for key in ("attribute", "parameter"):
            if isinstance(details.get(key), str):
                details[key] = _abbreviate(details[key])
        if "bindings" in details:
            # Do not abbreviate dictionary keys: two names could collapse into one.
            values = details["bindings"]
            short = {k: v for k, v in values.items() if len(k) <= 160}
            if len(short) < len(values):
                details["bindings"] = short
                details["bindings_omitted"] = len(values) - len(short)
        pos = src.position(self.offset)
        start = lines[pos["line"] - 1]
        end = lines[pos["line"]] if pos["line"] < len(lines) else len(src.text)
        while end > start and src.text[end - 1] in "\r\n":
            end -= 1
        # Slice before copying a potentially minified, single-line document.
        if end - start > SNIPPET_LIMIT:
            left = max(start, min(self.offset - SNIPPET_LIMIT // 2, end - SNIPPET_LIMIT))
            details["snippet_column"] = left - start + 1
            start, end = left, left + SNIPPET_LIMIT
        return {
            **pos,
            **details,
            "code": self.code,
            **({"seed": self.seed} if self.seed is not None else {}),
            **({"frame": self.frame} if self.frame is not None else {}),
            "message": _abbreviate(str(self), 512),
            "snippet": src.text[start:end],
            "runtime_checked": False,
            "calls": [{"name": _abbreviate(name), **location(at)} for name, at in calls],
            "node": {"name": _abbreviate(self.origin[0]), **location(self.origin[1])} if self.origin else None,
        }


def from_native(data, *, sources=None, diagnostic=None):
    """Restore the exception and source context from a compiler diagnostic."""
    exc = VelaError(data["at"], data["message"], data["code"])
    exc.details.update(data.get("details", {}))
    exc.frame = data.get("frame")
    exc.stack = tuple(map(tuple, data.get("stack", ())))
    if diagnostic:
        exc.seed = diagnostic.get("seed")
        node = diagnostic.get("node")
        if node:
            exc.origin = node["name"], node["offset"]
        for key in ("imports", "bindings", "parameter", "attribute"):
            if diagnostic.get(key) is not None:
                exc.details[key] = diagnostic[key]
    if sources:
        # Native call offsets are local to their files. Existing Python tools
        # index the same source collection with a single absolute offset.
        files = data.get("call_files", ())
        exc.stack = tuple((name, at + sources.bases[files[i] if i < len(files) else 0])
                          for i, (name, at) in enumerate(exc.stack))
        if exc.origin:
            name, at = exc.origin
            exc.origin = name, at + sources.bases[data.get("file") or 0]
        exc.sources = sources
        exc.source_file = sources.files[data.get("file") or 0]
        exc.file = exc.source_file.name
    return exc
