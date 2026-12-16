"""VELA command line. Only successful builds replace output files."""

from __future__ import annotations

import argparse
import json
import os
import sys
import unicodedata
from dataclasses import fields
from pathlib import Path
from tempfile import NamedTemporaryFile

from . import (
    AudioOptions,
    Compiler,
    Limits,
    VelaError,
    format_source,
    import_svg,
    optimize,
    serialize,
)
from .audio.core.pcm import TRACK_COUNT
from .compiler import VERSION
from .media.compile import compiled_media
from .modules import FileModules
from .space3d.backend import BACKENDS
from .vm.runtime import BUDGET_M, budget_text, validate_seed


def parse_seed(text):
    try:
        return validate_seed(int(text))
    except ValueError as exc:
        raise argparse.ArgumentTypeError(str(exc)) from None


def budget_type(unit):
    def parse(text):
        try:
            return int(text[:-1]) * unit if text.endswith("M") else int(text)
        except ValueError:
            raise argparse.ArgumentTypeError("需要整数，可加 M 后缀") from None

    return parse


def atomic(path, data):
    if path in (None, "-"):
        sys.stdout.buffer.write(data)
        return
    path = Path(path)
    with NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        try:
            temp.write(data)
            temp.close()
            os.replace(temp.name, path)
        finally:
            Path(temp.name).unlink(missing_ok=True)


def report(exc, text, filename, level="error", as_json=False):
    d = exc.diagnostic(text, filename)
    if as_json:
        print(json.dumps({**d, "level": level}, ensure_ascii=False), file=sys.stderr)
        return
    col = d["column"] - 1
    start = max(0, col - 60)
    snippet = d["snippet"][start : col + 80].expandtabs(4)
    prefix = d["snippet"][start:col].expandtabs(4)
    width = sum(
        2 if unicodedata.east_asian_width(c) in "WF" else 1
        for c in prefix
        if not unicodedata.combining(c)
    )
    print(
        f"{d['file']}:{d['line']}:{col + 1}: {level}: {exc.code} {exc}\n  {snippet}\n  {' ' * width}^",
        file=sys.stderr,
    )
    for item in d.get("imports", []):
        print(f"  import {item['file']}:{item['line']}:{item['column']}", file=sys.stderr)
    for item in d["calls"] + ([d["node"]] if d["node"] else []):
        print(f"  → {item['name']} ({item.get('file', filename)}:{item['line']}:{item['column']})",
              file=sys.stderr)
    if "frame" in d and "keyframe" not in d:
        print(f"  三维采样帧 {d['frame']}", file=sys.stderr)
    if "global_frame" in d:
        print(f"  声轨 {d['track']}，声音事件 {d['event_index']}，"
              f"局部样本 {d['sample_index']}，全局帧 {d['global_frame']}",
              file=sys.stderr)
    if d.get("bindings"):
        print("  " + "  ".join(f"{k}={v}" for k, v in d["bindings"].items()), file=sys.stderr)
    if "seed" in d:
        print(f"  复现随机序列请使用 --seed {d['seed']}", file=sys.stderr)


def arguments(argv):
    cli = argparse.ArgumentParser(prog="vela", description=f"VELA {VERSION} → SVG / WAV / HTML")
    cli.add_argument("--version", action="version", version=f"VELA {VERSION}")
    commands = cli.add_subparsers(dest="command", required=True)
    commands.add_parser("clean", help="清理本工程的 VELA 构建产物")
    p = commands.add_parser("locate", help="从已编译的 SVG 元素反查 VELA 源码和宏调用链")
    p.add_argument("input", metavar="SVG")
    p.add_argument("--manifest", type=Path, help="编译清单，默认使用 SVG 同目录下的同名 .json")
    anchor = p.add_mutually_exclusive_group()
    anchor.add_argument("--id", help="元素的 id 或 xml:id，不带 #")
    anchor.add_argument("--index", type=int, help="元素前序编号，SVG 根为 0")
    p.add_argument("--path", type=int, nargs="+", default=(), metavar="N",
                   help="从指定元素或 SVG 根开始的 children 下标序列，从 0 计数")
    p.add_argument("--json-errors", action="store_true")
    builds = ("build", "compile", "check", "steps", "render", "diff", "export")
    for name in (*builds, "import-svg", "fmt", "optimize"):
        p = commands.add_parser(name)
        p.add_argument("input", nargs="?", default="-")
        p.add_argument("--json-errors", action="store_true")
        if name == "build":
            p.add_argument("--release", action="store_true", help="默认使用 -O2 优化并输出到 release/")
            p.add_argument("--no-cache", action="store_true", help="全量构建，跳过增量数据的读写")
            p.add_argument("--stats", action="store_true", help="向标准错误输出增量统计 JSON")
        if name not in ("check", "steps", "build"):
            p.add_argument("-o", "--output", required=name == "export")
        if name == "export":
            p.add_argument("--format", choices=("assets", "wav", "html"),
                           help="由 .wav/.html 后缀推断。assets 同时导出 SVG 和可选 WAV")
            p.add_argument("--start", type=float, default=0, help="源作品中的开始秒数")
            p.add_argument("--duration", type=float, help="成品时长（秒）")
        if name in (*builds, "optimize"):
            p.add_argument("--seed", type=parse_seed, help="固定编译期 Math.random() 的随机种子")
            group = p.add_mutually_exclusive_group()
            group.add_argument("--module-root", type=Path, help="允许导入的项目目录，默认入口所在目录")
            group.add_argument("--no-imports", action="store_true", help="禁用文件导入")
        if name in builds:
            p.add_argument("--sample-rate", type=int, choices=(44100, 48000), default=48000)
            p.add_argument("--track", type=int, action="append", default=[], metavar="ID",
                           help=f"只混合指定声轨（0–{TRACK_COUNT - 1}），可重复指定，默认混合全部")
            p.add_argument("--clip", choices=("error", "hard"), default="error",
                           help="混音超幅时出错或硬削波")
            p.add_argument("--strict-refs", action="store_true")
            p.add_argument("--strict-svg", action="store_true", help="校验 SVG 几何、路径与动画数据")
            p.add_argument("--backend", choices=BACKENDS, help="编译期计算后端")
            p.add_argument("--3d-backend", dest="backend3d", choices=BACKENDS)
            p.add_argument("--jobs", type=int, choices=range(1, 65), metavar="N",
                           help="C++ 三维采样的最大线程数（1–64），默认自动选择")
            p.add_argument("--no-numeric", dest="numeric", action="store_false",
                           help="关闭数值加速，使用普通虚拟机执行")
            p.add_argument(
                "--projection-digits", type=int, choices=range(7), default=6,
                help="三维投影坐标保留的小数位数，默认 6",
            )
            p.add_argument("-O", "--optimization", type=int, choices=(0, 1, 2),
                           default=None if name == "build" else 0,
                           help="SVG 编码：0 保留原输出，1 紧凑编码，2 自适应插值")
            p.add_argument("--visual-error", type=float,
                           help="-O2 投影顶点拟合阈值，单位为画布坐标，默认 0.15")
            p.add_argument("--optimize-2d", action="store_true",
                           help="优化二维折线、线性 d 动画，复用静态图形和样式，需 -O1 或 -O2")
            p.add_argument("--svg-target", choices=("portable", "chromium"), default="portable",
                           help="chromium 可用 CSS d 属性复用多层路径，需 -O2 --optimize-2d")
            p.add_argument("--manifest")
            for field in fields(Limits):
                unit = BUDGET_M.get(field.name)
                help_text = None
                if unit:
                    label = "步" if field.name == "steps" else "字节"
                    help_text = f"默认 {budget_text(field.name, field.default)}，1M = {unit:,} {label}"
                p.add_argument(
                    "--max-" + field.name.replace("_", "-"),
                    type=budget_type(unit) if unit else int,
                    default=field.default,
                    help=help_text,
                )
        if name in ("render", "diff"):
            p.add_argument(
                "--time",
                nargs=1 if name == "render" else "+",
                type=float,
                default=[0.0] if name == "render" else None,
                required=name == "diff",
                help="从文档开始计算的秒数",
            )
            p.add_argument("--width", type=int)
            p.add_argument("--height", type=int)
            p.add_argument(
                "--region",
                nargs=4,
                type=int,
                metavar=("X", "Y", "W", "H"),
                help="像素反查区域，不裁剪原图",
            )
            p.add_argument(
                "--probe", type=int, default=8, help="最多逐个隐藏多少个候选图元，0 至 64"
            )
            p.add_argument("--report", help="保存源码反查 JSON，使用 - 写标准输出")
            if name == "diff":
                p.add_argument("--against", type=Path, help="与同尺寸参考 PNG 比较，只需一个时刻")
                p.add_argument(
                    "--threshold", type=int, default=0, help="预乘 RGBA 单通道差值阈值，0 至 255"
                )
        if name == "steps":
            p.add_argument("--snapshot-dir", type=Path)
        if name in ("fmt", "import-svg"):
            p.add_argument("--compact", action="store_true")
        if name == "import-svg":
            p.add_argument("--fidelity", choices=["exact"], default="exact")
        if name == "optimize":
            p.add_argument("--encoding", default="o200k_base")
    bench = commands.add_parser("bench").add_subparsers(dest="action", required=True)
    bench.add_parser("prepare")
    p = bench.add_parser("repr")
    p.add_argument("--manifest", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--encoding", default="o200k_base")
    p.add_argument("--save-dir", type=Path)
    p.add_argument("--render-evidence", type=Path)
    p = bench.add_parser("generate")
    p.add_argument("--config", type=Path, required=True)
    p.add_argument("--tasks", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--live", action="store_true", help="实际发送 API 请求，默认 dry-run")
    args = cli.parse_args(argv)
    if args.command == "locate":
        return args
    if args.command in builds and any(not 0 <= t < TRACK_COUNT for t in args.track):
        cli.error(f"--track 需要 0 到 {TRACK_COUNT - 1} 的整数")
    if args.command in ("render", "diff") and args.report == "-" and args.output in (None, "-"):
        cli.error("PNG 和 JSON 不能同时写入标准输出")
    if args.command == "diff" and len(args.time) != (1 if args.against else 2):
        cli.error("diff 需要 --time T1 T2，或 --time T --against 参考.png")
    outputs = [getattr(args, "output", None)]
    if args.command == "build":
        from .incremental.project import paths

        if args.input == "-":
            cli.error("build 需要 .vela 文件路径")
        if args.optimization is None:
            args.optimization = 2 if args.release else 0
        if args.release and args.optimization:
            args.optimize_2d = True
        try:
            args.output, args.directory = paths(args.input, args.release)
        except ValueError as exc:
            cli.error(str(exc))
        outputs = [str(args.output) + ext for ext in (".svg", ".wav")]
    if args.command == "export":
        if args.output == "-":
            cli.error("export 需要输出文件路径")
        if not args.format:
            args.format = Path(args.output).suffix[1:].lower()
            if args.format not in ("wav", "html"):
                cli.error("export 请使用 .wav、.html 后缀或指定 --format")
        if args.format == "assets":
            if args.start or args.duration is not None:
                cli.error("assets 只导出完整资产，不接受 --start 或 --duration")
            outputs = [args.output + ext for ext in (".svg", ".wav")]
    destinations = [
        Path(d).resolve()
        for d in [
            getattr(args, "out", None),
            getattr(args, "report", None),
            *outputs,
            getattr(args, "manifest", None) if args.command != "bench" else None,
        ]
        if d and d != "-"
    ]
    if len(destinations) != len(set(destinations)) or any(
        path in other.parents for path in destinations for other in destinations
    ):
        cli.error("输出路径冲突")
    for key in (
        "input",
        "against",
        "config",
        "tasks",
        "render_evidence",
        "manifest" if args.command == "bench" else "",
    ):
        source = getattr(args, key, None)
        if source and source != "-" and Path(source).resolve() in destinations:
            cli.error("输入与输出文件不能相同")
    args.destinations = destinations
    return args


def module_files(args):
    if args.no_imports or (args.input == "-" and args.module_root is None):
        return None
    return FileModules(args.input, args.module_root, args.destinations)


def build(args, text, filename):
    snapshots = 0

    def step(event, doc):
        nonlocal snapshots
        if "line" not in event:
            event.update(vm.sources.position(event["offset"]))
        if args.snapshot_dir and event["kind"] == "node" and vm.root_count == 1:
            snapshots += 1
            args.snapshot_dir.mkdir(parents=True, exist_ok=True)
            path = args.snapshot_dir / f"{snapshots:06d}.svg"
            atomic(path, serialize(doc))
            event["snapshot"] = str(path)
        if (
            args.snapshot_dir and event["kind"] == "document"
            and any(vm.svg_stats[k] for k in ("style_rules", "paths_2d", "reuse_bytes_saved"))
        ):
            # Document-wide passes need the full tree. Keep the last snapshot in sync.
            path = args.snapshot_dir / f"{snapshots:06d}.svg"
            atomic(path, serialize(doc))
            event["snapshot"] = str(path)
        print(json.dumps(event, ensure_ascii=False), flush=True)

    compiler, extra = Compiler, {}
    if args.command == "build":
        from .incremental.project import check_paths

        check_paths(args.output, args.directory, args.manifest)
        if not args.no_cache:
            from .incremental import IncrementalCompiler

            compiler, extra = IncrementalCompiler, {"directory": args.directory}
    vm = compiler(
        text, filename=filename, modules=module_files(args), **extra,
        strict_refs=args.strict_refs,
        strict_svg=args.strict_svg,
        projection_digits=args.projection_digits,
        optimization=args.optimization,
        numeric=args.numeric,
        jobs=args.jobs,
        visual_error=args.visual_error,
        optimize_2d=args.optimize_2d,
        svg_target=args.svg_target,
        backend=args.backend,
        backend3d=args.backend3d,
        seed=args.seed,
        audio=AudioOptions(sample_rate=args.sample_rate, clip=args.clip, tracks=tuple(args.track)),
        limits=Limits(**{f.name: getattr(args, "max_" + f.name) for f in fields(Limits)}),
        on_step=step if args.command == "steps" else None,
    )
    output = vm.check() if args.command == "check" else vm.compile(
        svg_only=args.command in ("compile", "render", "diff")
    )
    for warning in vm.warnings:
        report(warning, text, filename, "warning", args.json_errors)
    if args.command in ("export", "build"):
        from .media.export import export_files

        media = compiled_media(vm, output)
        if args.manifest:
            from .tools.bench import provenance

            media.manifest.update({**provenance(), **media.manifest, "source": filename})
        store = getattr(vm, "store", None)
        result = export_files(
            media, getattr(args, "format", "assets"), args.output, store=store,
            start=getattr(args, "start", 0), duration=getattr(args, "duration", None),
            manifest_path=None if args.manifest == "-" else args.manifest,
            manifest_stream=sys.stdout.buffer if args.manifest == "-" else None,
        )
        if args.command == "build":
            from .incremental.project import record

            record(args.output, args.directory, result)
            if store:
                store.commit()
            if args.stats:
                print(json.dumps(dict(store.stats) if store else {"disabled": True}), file=sys.stderr)
        return
    elif args.command == "compile" and vm.audio_events:
        warning = VelaError(vm.audio_events[0].at, "SVG 只包含画面，音画作品请使用 vela export",
                            "W_AUDIO_OMITTED")
        warning.stack = vm.audio_events[0].calls
        report(vm.locate_error(warning), text, filename, "warning", args.json_errors)
    elif args.command in ("render", "diff"):
        from .preview import inspect_frames

        reference = getattr(args, "against", None)
        try:
            image, result = inspect_frames(
                vm,
                output,
                args.time,
                width=args.width,
                height=args.height,
                region=args.region,
                threshold=getattr(args, "threshold", 0),
                probe=args.probe,
                reference=reference.read_bytes() if reference else None,
            )
        except VelaError:
            raise
        except ValueError as error:
            raise VelaError(0, str(error), "E_RENDER") from error
        result["source"] = filename
        if reference:
            result["reference"] = str(reference)
        if args.report:
            atomic(args.report, json.dumps(result, ensure_ascii=False, indent=2).encode())
        elif not args.json_errors and (args.command == "diff" or args.region):
            if args.command == "diff":
                print(
                    f"差异像素 {result['changed_pixels']}，最大通道差 {result['max_delta']}，范围 {result['bbox']}",
                    file=sys.stderr,
                )
            for node in result["nodes"]:
                chain = " → ".join(
                    f"{a['name']}@{a['file']}:{a['line']}" if "file" in a else f"{a['name']}@{a['line']}"
                    for a in node["calls"] + [node]
                )
                print(
                    f"  {node.get('file', filename)}:{node['line']}:{node['column']}  "
                    f"{chain}  影响 {node['affected_pixels']} 像素",
                    file=sys.stderr,
                )
        for message in result["browser_messages"]:
            if args.json_errors:
                report(VelaError(0, message, "E_RENDER"), text, filename, "warning", True)
            else:
                print("  Chromium " + message, file=sys.stderr)
        atomic(args.output, image)
    if args.manifest:
        from .tools.bench import provenance

        manifest = {**provenance(), **vm.manifest(output)}
        manifest["source"] = filename
        atomic(args.manifest, json.dumps(manifest, indent=2, ensure_ascii=False).encode())
    if args.command == "compile":
        atomic(args.output, output)


def main(argv=None):
    args = arguments(argv)
    filename, text = "<stdin>", ""
    try:
        if args.command == "clean":
            from .incremental.project import clean

            clean()
            return 0
        if args.command == "bench":
            from .tools.bench import run

            return run(args)
        if args.command == "locate":
            from .tools.locate import locate

            filename = args.input
            result = locate(Path(filename), args.manifest, element_id=args.id,
                            index=args.index, path=args.path)
            print(json.dumps(result, ensure_ascii=False))
            return 0
        if args.input != "-":
            filename = args.input
        data = sys.stdin.buffer.read() if args.input == "-" else Path(filename).read_bytes()
        text = data.decode("utf-8")
        if args.command == "import-svg":
            result = import_svg(data, compact=args.compact, fidelity=args.fidelity)
        elif args.command == "fmt":
            result = format_source(text, compact=args.compact)
        elif args.command == "optimize":
            result = optimize(text, args.encoding, seed=args.seed, filename=filename,
                              modules=module_files(args))
        else:
            build(args, text, filename)
            return 0
        atomic(args.output, result.encode())
        return 0
    except VelaError as exc:
        report(exc, text, filename, as_json=getattr(args, "json_errors", False))
        return 1
    except RecursionError:
        report(VelaError(0, "超出嵌套限制", "E_BUDGET"), text, filename)
        return 1
    except KeyboardInterrupt:
        print("vela: 已中断", file=sys.stderr)
        return 130
    except (OSError, ValueError, ImportError, KeyError) as error:
        print(f"vela: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
