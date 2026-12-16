"""Source-aware VELA diagnostics shared by all compilation stages."""

from .sources import Source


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

        def location(at):
            if self.sources:
                return self.sources.position(at)
            position = src.position(at)
            position.pop("file")
            return position

        chain = []
        via = src.via
        while via is not None:
            chain.append(self.sources.position(via))
            via = self.sources.lookup(via).via
        pos = src.position(self.offset)
        start = lines[pos["line"] - 1]
        end = lines[pos["line"]] if pos["line"] < len(lines) else len(src.text)
        return {
            **pos,
            **self.details,
            **({"imports": chain[::-1]} if chain else {}),
            "code": self.code,
            **({"seed": self.seed} if self.seed is not None else {}),
            **({"frame": self.frame} if self.frame is not None else {}),
            "message": str(self),
            "snippet": src.text[start:end].rstrip("\r\n"),
            "runtime_checked": False,
            "calls": [{"name": name, **location(at)} for name, at in self.stack],
            "node": {"name": self.origin[0], **location(self.origin[1])} if self.origin else None,
        }
