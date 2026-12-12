"""Command-line interface for VELA 0.1."""
import argparse
from bisect import bisect_right
import json
import os
from pathlib import Path
import re
import sys
import unicodedata

from . import Parser, VelaError, serialize
from .model import Literal


class SourceMap:
    def __init__(self, source: str, path: str):
        self.source = source
        self.path = path
        self.starts = [0] + [m.end() for m in re.finditer(r"\r\n?|\n", source)]

    def location(self, offset: int) -> tuple[int, int]:
        line = bisect_right(self.starts, offset)
        return line, offset - self.starts[line - 1] + 1

    def report(self, offset: int, message: str, level="error") -> None:
        line, col = self.location(offset)
        start = self.starts[line - 1]
        end = self.starts[line] if line < len(self.starts) else len(self.source)
        left, right = max(start, offset - 60), min(end, offset + 80)
        excerpt = self.source[left:right].rstrip("\r\n").expandtabs(4)
        prefix = self.source[left:offset].expandtabs(4)
        width = sum(2 if unicodedata.east_asian_width(c) in "WF" else 1
                    for c in prefix if not unicodedata.combining(c))
        print(f"{self.path}:{line}:{col}: {level}: {message}\n"
              f"  {excerpt}\n  {' ' * width}^", file=sys.stderr)


def print_steps(parser: Parser, source: SourceMap) -> None:
    for step in parser.steps():
        line, col = source.location(step.offset)
        first = parser.document.nodes[0]
        raw = isinstance(first, Literal) and first.kind == "raw-svg"
        pending = sorted(parser.references.pending)
        print(json.dumps({
            "kind": step.kind, "name": step.name, "line": line, "column": col,
            "syntax_complete": True, "structure_valid": None if raw else True,
            "dependencies": None if raw else ("pending" if pending else "resolved"),
            "pending": pending, "runtime_checked": False,
        }, ensure_ascii=False), flush=True)


def main(argv=None) -> int:
    cli = argparse.ArgumentParser(prog="vela", description="VELA 0.1 → SVG")
    cli.add_argument("input", nargs="?", default="-", help=".vela 文件，默认从标准输入读取")
    cli.add_argument("-o", "--output", help="SVG 输出文件，默认写入标准输出")
    mode = cli.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="只验证，不写入 SVG")
    mode.add_argument("--steps", action="store_true", help="按节点边界输出 JSON Lines")
    mode.add_argument("--snapshot", action="store_true", help="在节点边界临时闭合尚未结束的块")
    cli.add_argument("--strict-refs", action="store_true", help="本地引用未解析或 ID 重复时返回失败")
    cli.add_argument("--version", action="version", version="VELA 0.1")
    args = cli.parse_args(argv)
    if args.output and (args.check or args.steps):
        cli.error("--check 和 --steps 不写入 SVG，请移除 -o")
    if args.strict_refs and args.snapshot:
        cli.error("--snapshot 允许前向引用，请在完整文档上使用 --strict-refs")

    filename = "<stdin>" if args.input == "-" else args.input
    try:
        data = sys.stdin.buffer.read() if args.input == "-" else Path(args.input).read_bytes()
        try:
            text = data.decode("utf-8")
        except UnicodeDecodeError as error:
            prefix = data[:error.start].decode("utf-8")
            SourceMap(prefix, filename).report(len(prefix), "源文件必须是 UTF-8")
            return 1
        source = SourceMap(text, filename)
        parser = Parser(text)
        if args.steps:
            print_steps(parser, source)
        else:
            parser.parse(snapshot=args.snapshot)
        output = serialize(parser.document)
        refs = parser.references
        level = "error" if args.strict_refs else "warning"
        for name, offset in refs.duplicates:
            source.report(offset, f"重复的 ID {name!r}", level)
        for name, offset in refs.pending.items():
            source.report(offset, f"待解析的本地引用 #{name}", level)
        if args.strict_refs and (refs.pending or refs.duplicates):
            return 1
        if not (args.steps or args.check):
            if args.output in (None, "-"):
                sys.stdout.buffer.write(output)
                sys.stdout.buffer.flush()
            else:
                target = Path(args.output)
                if args.input != "-" and target.exists() and target.samefile(args.input):
                    cli.error("输入与输出文件不能相同")
                target.write_bytes(output)
        return 0
    except VelaError as error:
        source.report(error.offset, str(error))
        return 1
    except BrokenPipeError:
        # A consumer such as head may finish before the last step. Avoid
        # another failed flush when the interpreter shuts down.
        with open(os.devnull, "wb") as sink:
            os.dup2(sink.fileno(), sys.stdout.fileno())
        return 1
    except OSError as error:
        print(f"vela: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
