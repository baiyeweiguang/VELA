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
            raise argparse.ArgumentTypeError("Expected an integer with an optional M suffix") from None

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
    col = d["column"] - d.get("snippet_column", 1)
    start = max(0, col - 60)
    snippet = d["snippet"][start : col + 80].expandtabs(4)
    prefix = d["snippet"][start:col].expandtabs(4)
    width = sum(
        2 if unicodedata.east_asian_width(c) in "WF" else 1
        for c in prefix
        if not unicodedata.combining(c)
    )
    print(
        f"{d['file']}:{d['line']}:{d['column']}: {level}: {exc.code} {d['message']}\n  {snippet}\n  {' ' * width}^",
        file=sys.stderr,
    )

    def frames(key):
        gap = d.get(key + "_omitted")
        for i, item in enumerate(d.get(key, [])):
            if gap and i == gap["after"]:
                print(f"  … {gap['count']} {key} omitted", file=sys.stderr)
            yield item
        if key == "calls" and d["node"]:
            yield d["node"]

    for item in frames("imports"):
        print(f"  import {item['file']}:{item['line']}:{item['column']}", file=sys.stderr)
    for item in frames("calls"):
        print(f"  → {item['name']} ({item.get('file', filename)}:{item['line']}:{item['column']})",
              file=sys.stderr)
    if "frame" in d and "keyframe" not in d:
        print(f"  3D sample frame {d['frame']}", file=sys.stderr)
    if "global_frame" in d:
        print(f"  Track {d['track']}, audio event {d['event_index']}, "
              f"local sample {d['sample_index']}, global frame {d['global_frame']}",
              file=sys.stderr)
    if d.get("bindings"):
        print("  " + "  ".join(f"{k}={v}" for k, v in d["bindings"].items()), file=sys.stderr)
    if "seed" in d:
        print(f"  Replay the random sequence with --seed {d['seed']}", file=sys.stderr)


def arguments(argv):
    cli = argparse.ArgumentParser(prog="vela", description=f"VELA {VERSION} → SVG / WAV / HTML")
    cli.add_argument("--version", action="version", version=f"VELA {VERSION}")
    commands = cli.add_subparsers(dest="command", required=True)
    commands.add_parser("clean", help="Remove this project's VELA build outputs")
    p = commands.add_parser("locate", help="Trace a compiled SVG element to its VELA source and macro call stack")
    p.add_argument("input", metavar="SVG")
    p.add_argument("--manifest", type=Path, help="Compiler manifest (default: a .json file next to the SVG with the same stem)")
    anchor = p.add_mutually_exclusive_group()
    anchor.add_argument("--id", help="Element id or xml:id without the leading #")
    anchor.add_argument("--index", type=int, help="Element index in preorder, starting at 0 for the SVG root")
    p.add_argument("--path", type=int, nargs="+", default=(), metavar="N",
                   help="Zero-based child element indices relative to the selected element or SVG root")
    p.add_argument("--json-errors", action="store_true")
    builds = ("build", "compile", "check", "steps", "render", "diff", "export")
    for name in (*builds, "import-svg", "fmt", "optimize"):
        p = commands.add_parser(name)
        p.add_argument("input", nargs="?", default="-")
        p.add_argument("--json-errors", action="store_true")
        if name == "build":
            p.add_argument("--release", action="store_true", help="Write to release/ with -O2 by default")
            p.add_argument("--no-cache", action="store_true", help="Build from scratch without reading or writing the incremental cache")
            p.add_argument("--stats", action="store_true", help="Write incremental build statistics as JSON to stderr")
        if name not in ("check", "steps", "build"):
            p.add_argument("-o", "--output", required=name == "export")
        if name == "export":
            p.add_argument("--format", choices=("assets", "wav", "html"),
                           help="Infer from .wav or .html. Use assets for SVG and optional WAV")
            p.add_argument("--start", type=float, default=0, help="Start time in the source work, in seconds")
            p.add_argument("--duration", type=float, help="Output duration in seconds")
        if name in (*builds, "optimize"):
            p.add_argument("--seed", type=parse_seed, help="Set the compile-time Math.random() seed")
            group = p.add_mutually_exclusive_group()
            group.add_argument("--module-root", type=Path, help="Project directory for imports (default: entry file directory)")
            group.add_argument("--no-imports", action="store_true", help="Disable file imports")
        if name in builds:
            p.add_argument("--sample-rate", type=int, choices=(44100, 48000), default=48000)
            p.add_argument("--track", type=int, action="append", default=[], metavar="ID",
                           help=f"Mix only this track (0 to {TRACK_COUNT - 1}). Repeat to select more tracks. Default is all tracks")
            p.add_argument("--clip", choices=("error", "hard"), default="error",
                           help="Report an error or hard-clip samples when the mix exceeds [-1,1]")
            p.add_argument("--strict-refs", action="store_true")
            p.add_argument("--strict-svg", action="store_true", help="Validate SVG geometry, paths and animation data")
            p.add_argument("--backend", choices=BACKENDS, help="Compile-time execution backend")
            p.add_argument("--3d-backend", dest="backend3d", choices=BACKENDS)
            p.add_argument("--jobs", type=int, choices=range(1, 65), metavar="N",
                           help="Maximum threads for C++ 3D sampling (1 to 64, automatic by default)")
            p.add_argument("--no-numeric", dest="numeric", action="store_false",
                           help="Run on the standard VM without numeric acceleration")
            p.add_argument(
                "--projection-digits", type=int, choices=range(7), default=6,
                help="Decimal places for projected 3D coordinates (default: 6)",
            )
            p.add_argument("-O", "--optimization", type=int, choices=(0, 1, 2),
                           default=None if name == "build" else 0,
                           help="SVG encoding (0 for original output, 1 for compact encoding, 2 for adaptive interpolation)")
            p.add_argument("--visual-error", type=float,
                           help="Projected vertex fitting tolerance for -O2 in canvas units (default: 0.15)")
            p.add_argument("--optimize-2d", action="store_true",
                           help="Optimize 2D polylines and linear d animations and reuse static shapes and styles. Requires -O1 or -O2")
            p.add_argument("--svg-target", choices=("portable", "chromium"), default="portable",
                           help="The chromium target can share layered paths using the CSS d property. Requires -O2 --optimize-2d")
            p.add_argument("--manifest")
            for field in fields(Limits):
                unit = BUDGET_M.get(field.name)
                help_text = None
                if unit:
                    label = "steps" if field.name == "steps" else "bytes"
                    help_text = f"Default {budget_text(field.name, field.default)} (1M = {unit:,} {label})"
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
                help="Time in seconds from the start of the document",
            )
            p.add_argument("--width", type=int)
            p.add_argument("--height", type=int)
            p.add_argument(
                "--region",
                nargs=4,
                type=int,
                metavar=("X", "Y", "W", "H"),
                help="Trace pixels in this region without cropping the image",
            )
            p.add_argument(
                "--probe", type=int, default=8, help="Maximum number of candidate shapes to hide one at a time (0 to 64)"
            )
            p.add_argument("--report", help="Save the source trace as JSON. Use - for stdout")
            if name == "diff":
                p.add_argument("--against", type=Path, help="Compare one frame against a reference PNG of the same size")
                p.add_argument(
                    "--threshold", type=int, default=0, help="Per-channel difference threshold for premultiplied RGBA (0 to 255)"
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
    p.add_argument("--live", action="store_true", help="Send API requests. The default is a dry run")
    args = cli.parse_args(argv)
    if args.command == "locate":
        return args
    if args.command in builds and any(not 0 <= t < TRACK_COUNT for t in args.track):
        cli.error(f"--track must be an integer from 0 to {TRACK_COUNT - 1}")
    if args.command in ("render", "diff") and args.report == "-" and args.output in (None, "-"):
        cli.error("PNG and JSON cannot both use stdout")
    if args.command == "diff" and len(args.time) != (1 if args.against else 2):
        cli.error("diff requires --time T1 T2 or --time T --against reference.png")
    outputs = [getattr(args, "output", None)]
    if args.command == "build":
        from .incremental.project import paths

        if args.input == "-":
            cli.error("build requires a .vela file path")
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
            cli.error("export requires an output file path")
        if not args.format:
            args.format = Path(args.output).suffix[1:].lower()
            if args.format not in ("wav", "html"):
                cli.error("Use a .wav or .html extension or specify --format")
        if args.format == "assets":
            if args.start or args.duration is not None:
                cli.error("The assets format exports the entire work. Omit --start and --duration")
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
        cli.error("Output paths conflict")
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
            cli.error("Input and output files must be distinct")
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
    svg_only = args.command in ("compile", "render", "diff")
    if args.command == "build":
        from .incremental.project import check_paths

        check_paths(args.output, args.directory, args.manifest)
        if not args.no_cache:
            from .incremental import IncrementalCompiler

            compiler, extra = IncrementalCompiler, {"directory": args.directory}
    elif svg_only and args.input != "-":
        from .incremental.project import preview_store

        # Revalidate the source, modules and settings. A build's final SVG may
        # be stale or include side effects from sampling its sound events.
        if store := preview_store(args.input):
            from .incremental import IncrementalCompiler

            compiler, extra = IncrementalCompiler, {"store": store}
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
    output = vm.check() if args.command == "check" else vm.compile(svg_only=svg_only)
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
        warning = VelaError(vm.audio_events[0].at, "SVG contains visuals only. Use vela export to include audio",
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
                    f"Changed pixels {result['changed_pixels']}, maximum channel difference {result['max_delta']}, bounds {result['bbox']}",
                    file=sys.stderr,
                )
            for node in result["nodes"]:
                chain = " → ".join(
                    f"{a['name']}@{a['file']}:{a['line']}" if "file" in a else f"{a['name']}@{a['line']}"
                    for a in node["calls"] + [node]
                )
                print(
                    f"  {node.get('file', filename)}:{node['line']}:{node['column']}  "
                    f"{chain}  pixels affected {node['affected_pixels']}",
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
        report(VelaError(0, "Nesting limit exceeded", "E_BUDGET"), text, filename)
        return 1
    except KeyboardInterrupt:
        print("vela: interrupted", file=sys.stderr)
        return 130
    except (OSError, ValueError, ImportError, KeyError) as error:
        print(f"vela: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
