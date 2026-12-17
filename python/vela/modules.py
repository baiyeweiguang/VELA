"""Explicit project file capability for the Rust compiler."""

from pathlib import Path

from .common.errors import VelaError


class FileModules:
    """Explicit project file access. File identity follows the resolved target."""

    def __init__(self, entry, root=None, outputs=()):
        file = Path(entry).resolve() if entry != "-" else None
        if file is None and not root:
            raise ValueError("Provide a project directory for standard input")
        self.root = Path(root).resolve() if root else file.parent
        self.entry = file or self.root / "<stdin>"
        self.outputs = {Path(output).resolve() for output in outputs}

    def key(self, path, at):
        try:
            return path.relative_to(self.root).as_posix()
        except ValueError:
            raise VelaError(at, "Module path is outside the project directory", "E_IMPORT_PATH") from None
