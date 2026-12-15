"""Link static imports before evaluation. Only FileModules can read from disk."""

from __future__ import annotations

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


def module_path(parent, spec, at):
    # A portable relative name, also for virtual projects on Windows.
    if (
        not spec.startswith(("./", "../"))
        or not spec.endswith(".vela")
        or any(c in spec for c in "\\:\0")
        or any(ord(c) < 32 for c in spec)
    ):
        raise VelaError(at, '需要相对模块路径，如 "./lib.vela"', "E_IMPORT_PATH")
    path = posixpath.normpath(posixpath.join(posixpath.dirname(parent), spec))
    if path.startswith(("../", "/")):
        raise VelaError(at, f"模块路径超出项目目录 {spec!r}", "E_IMPORT_PATH")
    return path


def virtual_name(name):
    if not isinstance(name, str) or name.startswith("/"):
        raise VelaError(0, "虚拟文件名需要项目内相对路径", "E_IMPORT_PATH")
    return module_path("", "./" + name, 0)


class FileModules:
    """Explicit CLI capability. File identity follows the resolved target."""

    def __init__(self, entry, root=None, outputs=()):
        file = Path(entry).resolve() if entry != "-" else None
        self.root = Path(root).resolve() if root else file.parent
        self.entry = file or self.root / "<stdin>"
        self.outputs = set(outputs)

    def key(self, path, at):
        try:
            return path.relative_to(self.root).as_posix()
        except ValueError:
            raise VelaError(at, "模块路径超出项目目录", "E_IMPORT_PATH") from None

    def resolve(self, path, at):
        try:
            file = (self.root / path).resolve()
            key = self.key(file, at)
            if not key.endswith(".vela") or file in self.outputs:
                raise VelaError(
                    at, f"非法模块或与输出文件冲突 {path!r}", "E_IMPORT_PATH"
                )
            if not file.is_file():
                raise VelaError(at, f"找不到模块 {path!r}", "E_IMPORT_NOT_FOUND")
            return key, str(file)
        except (OSError, RuntimeError) as exc:
            raise VelaError(at, f"无法解析模块 {path!r}", "E_IMPORT_PATH") from exc

    def read(self, name, remaining, at):
        try:
            with open(name, "rb") as stream:
                size = os.fstat(stream.fileno()).st_size
                return stream.read(min(size, remaining) + 1)
        except OSError as exc:
            raise VelaError(at, f"无法读取模块 {name!r}", "E_IMPORT_NOT_FOUND") from exc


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
                    "库顶层只允许导入和声明 const、function、macro，"
                    "请将绘制和声音放入宏内",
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
                    raise VelaError(0, f"重复的模块路径 {key!r}", "E_IMPORT_PATH")
                self.virtual[key] = name
        elif modules is None:
            path = entry.name
        else:
            raise TypeError("modules 需要虚拟文件映射")
        self.modules = modules
        self.entry = Module(path, entry, program, parser.imports, parser.exports)
        self.units = {self.identity(path): self.entry}
        self.order = []

    def identity(self, path):
        return os.path.normcase(path) if self.files else path

    def load(self, vm, parent, ref, at):
        if self.modules is None:
            raise VelaError(
                at, "未提供模块，请传入 modules 映射或指定项目目录", "E_IMPORT_DISABLED"
            )
        path = module_path(parent.path, ref.path, at)
        name = path
        if self.files:
            path, name = self.files.resolve(path, at)
        key = self.identity(path)
        if key in self.units:
            return self.units[key]
        if len(self.units) > vm.limits.modules:
            raise vm.exceeded(at, "modules", len(self.units))
        try:
            if self.files:
                data = self.files.read(
                    name, vm.limits.source_bytes - vm.source_bytes, at
                )
                vm.source_bytes += len(data)
            else:
                if path not in self.virtual:
                    raise VelaError(at, f"找不到模块 {path!r}", "E_IMPORT_NOT_FOUND")
                text = self.modules[self.virtual[path]]
                if not isinstance(text, str):
                    raise VelaError(at, f"虚拟模块 {path!r} 需要源码字符串", "E_IMPORT")
                vm.source_bytes += len(text.encode())
            if vm.source_bytes > vm.limits.source_bytes:
                raise vm.exceeded(at, "source_bytes", vm.source_bytes)
            if self.files:
                text = data.decode()
        except UnicodeError as exc:
            raise VelaError(at, f"模块 {path!r} 需要 UTF-8 编码", "E_IMPORT") from exc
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
                    elif ref.path == "std:3d":
                        # Resolve even empty imports before any initializer or cache hit.
                        vm.backend3d.require_stdlib(at)
                        from .space3d.extend.api import EXPORTS
                    else:
                        raise VelaError(at, f"未知标准模块 {ref.path!r}", "E_IMPORT_NOT_FOUND")

                    for name, local, pos in ref.names:
                        if name not in EXPORTS:
                            raise VelaError(
                                unit.source.base + pos, f"{ref.path} 未导出 {name}", "E_EXPORT"
                            )
                        unit.builtins[local] = EXPORTS[name]
                    continue
                if depth + 1 > vm.limits.module_depth:
                    raise vm.exceeded(at, "module_depth", depth + 1)
                dep = self.load(vm, unit, ref, at)
                if self.identity(dep.path) in active:
                    paths = list(active.values())
                    cycle = " → ".join(paths[paths.index(dep.path) :] + [dep.path])
                    raise VelaError(at, f"循环导入 {cycle}", "E_IMPORT_CYCLE")
                if not dep.depth:
                    yield visit(dep, depth + 1)
                if depth + dep.depth > vm.limits.module_depth:
                    raise vm.exceeded(at, "module_depth", depth + dep.depth)
                unit.depth = max(unit.depth, dep.depth)
                for name, local, pos in ref.names:
                    if name not in dep.exports:
                        raise VelaError(
                            unit.source.base + pos,
                            f"{dep.path} 未导出 {name}",
                            "E_EXPORT",
                        )
                    unit.bindings[local] = (dep, name)
            unit.depth += 1
            del active[self.identity(unit.path)]
            self.order.append(unit)

        run_blocks(visit(self.entry, 0))

    def manifest(self):
        return self.sources.manifest(unit.path for unit in self.units.values())
