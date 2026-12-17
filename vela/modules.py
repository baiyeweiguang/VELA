"""Link static imports before evaluation. Only FileModules can read from disk."""

from __future__ import annotations

import hashlib
import os
import posixpath
from collections.abc import Mapping
from dataclasses import dataclass, field, replace
from pathlib import Path

from .common.errors import VelaError
from .common.sources import Source
from .syntax.lexer import Token
from .syntax.parser import Block, Expr, Import, Parser, run_blocks
from .vm.builtins import Native

DECLARATIONS = {"function", "macro", "const"}
JAVASCRIPT = (".js", ".mjs", ".cjs")


def module_path(parent, spec, at, suffixes=(".vela",)):
    # A portable relative name, also for virtual projects on Windows.
    if (
        not spec.startswith(("./", "../"))
        or (suffixes is not None and not spec.endswith(suffixes))
        or any(c in spec for c in "\\:\0")
        or any(ord(c) < 32 or 0xD800 <= ord(c) <= 0xDFFF for c in spec)
    ):
        example = "./lib" + suffixes[0] if suffixes else "./file"
        raise VelaError(at, f'Expected a relative module path such as "{example}"', "E_IMPORT_PATH")
    path = posixpath.normpath(posixpath.join(posixpath.dirname(parent), spec))
    if path == ".." or path.startswith(("../", "/")):
        raise VelaError(at, f"Module path {spec!r} is outside the project directory", "E_IMPORT_PATH")
    return path


def virtual_name(name):
    if not isinstance(name, str) or name.startswith("/"):
        raise VelaError(0, "Virtual filenames must be relative to the project directory", "E_IMPORT_PATH")
    return module_path("", "./" + name, 0)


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

    def resolve(self, path, at, suffixes=(".vela",)):
        try:
            file = (self.root / path).resolve()
            key = self.key(file, at)
            if any(0xD800 <= ord(c) <= 0xDFFF for c in key):
                raise VelaError(at, "Project paths must be valid Unicode", "E_IMPORT_PATH")
            if (suffixes is not None and not key.endswith(suffixes)) or file in self.outputs:
                raise VelaError(
                    at, f"Invalid module path or output file conflict for {path!r}", "E_IMPORT_PATH"
                )
            if not file.is_file():
                raise VelaError(at, f"Module {path!r} not found", "E_IMPORT_NOT_FOUND")
            # Resolving a path removes symlinks, but distinct paths can still
            # name the same file. Also reject an input needed as a directory.
            for output in self.outputs:
                if file in output.parents or (output.exists() and output.samefile(file)):
                    raise VelaError(at, f"Output file conflict for {path!r}", "E_IMPORT_PATH")
            return key, str(file)
        except (OSError, RuntimeError) as exc:
            raise VelaError(at, f"Cannot resolve module {path!r}", "E_IMPORT_PATH") from exc

    def read(self, name, remaining, at):
        try:
            with open(name, "rb") as stream:
                size = os.fstat(stream.fileno()).st_size
                return stream.read(min(size, remaining) + 1)
        except OSError as exc:
            raise VelaError(at, f"Cannot read module {name!r}", "E_IMPORT_NOT_FOUND") from exc


def _shift(value, base):
    """Relocate one parsed module without recursion, including XML tokens."""
    if isinstance(value, Expr):
        return Expr(value.kind, value.at + base, (yield _shift(value.args, base)))
    if isinstance(value, Token):
        return replace(value, offset=value.offset + base)
    if isinstance(value, Block):
        block = Block()
        for stmt in value.code:
            block.append((yield _shift(stmt, base)))
        return block
    if isinstance(value, (tuple, list)):
        items = []
        for child in value:
            items.append((yield _shift(child, base)))
        return type(value)(items)
    return value


@dataclass
class Module:
    path: str
    source: Source
    block: Block
    imports: list[Import]
    exports: set[str]
    bindings: dict[str, tuple[Module, str]] = field(default_factory=dict)
    builtins: dict[str, Native] = field(default_factory=dict)
    env: dict | None = None
    depth: int = 0

    def check_library(self):
        for stmt in self.block.code:
            if stmt.kind not in DECLARATIONS:
                raise VelaError(
                    stmt.at,
                    "Only imports and const, function or macro declarations are allowed at library scope. "
                    "Place graphics and audio inside a macro",
                    "E_MODULE",
                )


class Project:
    def __init__(self, sources, modules, parser, program):
        self.sources = sources
        self.files = modules if isinstance(modules, FileModules) else None
        entry = self.sources.files[0]
        self.virtual = {}
        if self.files:
            path = self.files.key(self.files.entry, 0)
        elif isinstance(modules, Mapping):
            path = virtual_name(entry.name)
            for name in modules:
                key = virtual_name(name)
                if key in self.virtual or key == path:
                    raise VelaError(0, f"Duplicate module path {key!r}", "E_IMPORT_PATH")
                self.virtual[key] = name
        elif modules is None:
            path = entry.name
        else:
            raise TypeError("modules must be FileModules or a mapping of virtual files")
        self.modules = modules
        self.entry = Module(path, entry, program, parser.imports, parser.exports)
        self.units = {self.identity(path): self.entry}
        self.order = []

    def identity(self, path):
        return os.path.normcase(path) if self.files else path

    def check_module_budget(self, vm, at):
        # The entry is free. Include the dependency we are about to add.
        count = len(self.units) + len(self.js_modules)
        if count > vm.limits.modules:
            raise vm.exceeded(at, "modules", count)

    def javascript(self, vm, unit, ref, at):
        if self.modules is None:
            raise VelaError(at, "JavaScript imports require file imports and a project directory",
                            "E_IMPORT_DISABLED")
        if not self.files:
            raise VelaError(at, "Virtual projects support only .vela module paths", "E_IMPORT_PATH")
        if vm.node_executable is None:
            raise VelaError(at, "Trusted JavaScript imports require --node /absolute/path/to/node", "E_NODE")
        if ref.path.startswith("npm:"):
            # Resolution is relative to the importer, including nested node_modules.
            key = (self.identity(unit.path), ref.path)
            spec = ref.path
            if key not in self.js_modules:
                self.check_module_budget(vm, at)
                self.js_modules[key] = {"path": spec, "from": unit.path}
        else:
            path = module_path(unit.path, ref.path, at, JAVASCRIPT)
            path, spec = self.files.resolve(path, at, JAVASCRIPT)
            key = self.identity(path)
            if key not in self.js_modules:
                self.check_module_budget(vm, at)
                data = self.files.read(spec, vm.limits.source_bytes - vm.source_bytes, at)
                vm.source_bytes += len(data)
                if vm.source_bytes > vm.limits.source_bytes:
                    raise vm.exceeded(at, "source_bytes", vm.source_bytes)
                vm.charge(at, 1 + len(data) // 64, len(data))
                self.js_modules[key] = {
                    "path": path, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data),
                }
        return spec

    def load(self, vm, parent, ref, at):
        if self.modules is None:
            raise VelaError(
                at, "Provide a modules mapping or specify the project directory to load modules", "E_IMPORT_DISABLED"
            )
        path = module_path(parent.path, ref.path, at)
        name = path
        if self.files:
            path, name = self.files.resolve(path, at)
        key = self.identity(path)
        if key in self.units:
            return self.units[key]
        self.check_module_budget(vm, at)
        try:
            if self.files:
                data = self.files.read(
                    name, vm.limits.source_bytes - vm.source_bytes, at
                )
                vm.source_bytes += len(data)
            else:
                if path not in self.virtual:
                    raise VelaError(at, f"Module {path!r} not found", "E_IMPORT_NOT_FOUND")
                text = self.modules[self.virtual[path]]
                if not isinstance(text, str):
                    raise VelaError(at, f"Expected a source string for virtual module {path!r}", "E_IMPORT")
                vm.source_bytes += len(text.encode())
            if vm.source_bytes > vm.limits.source_bytes:
                raise vm.exceeded(at, "source_bytes", vm.source_bytes)
            if self.files:
                text = data.decode()
        except UnicodeError as exc:
            raise VelaError(at, f"Module {path!r} must use UTF-8", "E_IMPORT") from exc
        vm.charge(at, 1, 4 * len(text))
        src = self.sources.add(name, text, at)
        parser = Parser(text)
        try:
            block = parser.parse()
        except VelaError as exc:
            exc.offset += src.base
            raise
        block = run_blocks(_shift(block, src.base))
        unit = Module(path, src, block, parser.imports, parser.exports)
        unit.check_library()
        self.units[key] = unit
        return unit

    def link(self, vm):
        # DFS in textual import order. A shared dependency is initialized once,
        # but every route through the graph counts towards the depth bound.
        active = {}
        self.js_modules = vm.js_modules
        self.image_resources = vm.image_resources
        pending = []

        def visit(unit, depth):
            active[self.identity(unit.path)] = unit.path
            for ref in unit.imports:
                at = unit.source.base + ref.at
                vm.charge(at, 1 + len(ref.names), 96 * len(ref.names))
                # Built-ins are immutable bindings, never files, source units
                # or extra levels of user-defined module initialization.
                if ref.path.startswith("std:"):
                    if ref.path == "std:audio":
                        from .audio.extend.api import EXPORTS
                    elif ref.path == "std:image":
                        from .image import EXPORTS
                    elif ref.path == "std:3d":
                        # Resolve even empty imports before any initializer or cache hit.
                        vm.backend3d.require_stdlib(at)
                        from .space3d.extend.api import EXPORTS
                    else:
                        raise VelaError(at, f"Unknown standard module {ref.path!r}", "E_IMPORT_NOT_FOUND")

                    for name, local, pos in ref.names:
                        if name not in EXPORTS:
                            raise VelaError(
                                unit.source.base + pos, f"{ref.path} does not export {name}", "E_EXPORT"
                            )
                        unit.builtins[local] = EXPORTS[name]
                    continue
                if depth + 1 > vm.limits.module_depth:
                    raise vm.exceeded(at, "module_depth", depth + 1)
                if ref.path.startswith("npm:") or ref.path.endswith(JAVASCRIPT):
                    pending.append((unit, ref, at, self.javascript(vm, unit, ref, at)))
                    unit.depth = max(unit.depth, 1)
                    continue
                dep = self.load(vm, unit, ref, at)
                if self.identity(dep.path) in active:
                    paths = list(active.values())
                    cycle = " → ".join(paths[paths.index(dep.path) :] + [dep.path])
                    raise VelaError(at, f"Circular import detected ({cycle})", "E_IMPORT_CYCLE")
                if not dep.depth:
                    yield visit(dep, depth + 1)
                if depth + dep.depth > vm.limits.module_depth:
                    raise vm.exceeded(at, "module_depth", depth + dep.depth)
                unit.depth = max(unit.depth, dep.depth)
                for name, local, pos in ref.names:
                    if name not in dep.exports:
                        raise VelaError(
                            unit.source.base + pos,
                            f"{dep.path} does not export {name}",
                            "E_EXPORT",
                        )
                    unit.bindings[local] = (dep, name)
            unit.depth += 1
            del active[self.identity(unit.path)]
            self.order.append(unit)

        run_blocks(visit(self.entry, 0))

        # Finish validating the VELA graph before executing any module code.
        if pending:
            from .javascript import NodeBridge

            try:
                vm.node_bridge = NodeBridge(vm, vm.node_executable)
            except VelaError as exc:
                exc.offset = pending[0][2]
                raise
            functions = {}
            for unit, ref, at, spec in pending:
                parent = str(self.files.root / unit.path)
                exports = vm.node_bridge.link(spec, parent, [name for name, _, _ in ref.names], at)
                for name, local, _ in ref.names:
                    token = exports[name]
                    unit.builtins[local] = functions.setdefault(token, Native("js." + token))

    def manifest(self):
        return self.sources.manifest(
            (unit.path for unit in self.units.values()),
            javascript=self.js_modules.values(), images=self.image_resources.values(),
        )
