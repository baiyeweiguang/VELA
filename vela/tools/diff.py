"""Offline comparison of two finished SVGs and their optional WAVs."""

from __future__ import annotations

import hashlib
import json
import sys
from pathlib import Path
from xml.etree import ElementTree as ET

from ..common.errors import VelaError
from ..media.export import staged_files
from ..preview import compare_frames, viewport_size
from ..svg.model import SVG
from ..vm.runtime import budget_error
from .pcm_diff import compare_audio
from .svg_diff import compare_svg


def frame_paths(output, index):
    if not output:
        return {}
    path = Path(output)
    if path.suffix.lower() == ".png":
        return {"diff": path}
    return {key: path / f"{index:06d}-{key}.png" for key in ("left", "right", "diff")}


def _check(metric, value, limit):
    if value > limit:
        raise budget_error(0, metric, value, limit)


class _Tree(ET.TreeBuilder):
    """Reject DTDs before expansion and enforce input budgets during parsing."""

    def __init__(self, args):
        super().__init__()
        self.args = args
        self.depth = self.nodes = 0

    def doctype(self, name, pubid, system):
        raise ValueError("SVG comparison does not accept DTDs")

    def start(self, tag, attrs):
        self.depth += 1
        self.nodes += 1
        _check("depth", self.depth, self.args.max_depth)
        _check("nodes", self.nodes, self.args.max_nodes)
        return super().start(tag, attrs)

    def end(self, tag):
        self.depth -= 1
        return super().end(tag)


def _load(path, args):
    try:
        if not path.is_file():
            raise ValueError("Expected a regular SVG file")
        _check("source_bytes", path.stat().st_size, args.max_source_bytes)
        data = path.read_bytes()
        _check("source_bytes", len(data), args.max_source_bytes)
        root = ET.fromstring(data, parser=ET.XMLParser(target=_Tree(args)))
        if root.tag != f"{{{SVG}}}svg":
            raise ValueError(f'Expected an SVG root with xmlns="{SVG}"')
        size = viewport_size(root.attrib, args.width, args.height)
    except VelaError:
        raise
    except (ET.ParseError, LookupError, ValueError, OSError) as exc:
        raise VelaError(0, f"Cannot compare {path} ({exc})", "E_RENDER") from exc
    meta = dict(path=str(path), sha256=hashlib.sha256(data).hexdigest())
    return data, root, size, meta


def diff_files(args):
    """Write one JSON report and optionally stage each pair as it is sampled."""
    left, right = Path(args.input), args.against
    a, root_a, size, meta_a = _load(left, args)
    b, root_b, other, meta_b = _load(right, args)
    if size != other:
        raise VelaError(0, f"SVG canvas sizes differ ({size} and {other}). Specify --width and --height", "E_RENDER")
    svg = dict(bytes_equal=a == b, left=meta_a, right=meta_b, **compare_svg(root_a, root_b))
    audio = compare_audio(left.with_suffix(".wav"), right.with_suffix(".wav"))
    total = 0

    def charge(data):
        nonlocal total
        total += len(data)
        _check("export_bytes", total, args.max_export_bytes)

    def save(index, left, right, diff):
        paths = frame_paths(args.output, index)
        images = dict(left=left, right=right, diff=diff)
        for kind, path in paths.items():
            charge(images[kind])
            stage(path.name, path, images[kind])
        return {key: str(path) for key, path in paths.items()}

    with staged_files() as stage:
        try:
            visual = compare_frames(
                a, b, args.time, size=size, region=args.region, threshold=args.threshold,
                save=save if args.output else None,
            )
        except VelaError:
            raise
        except ValueError as exc:
            raise VelaError(0, str(exc), "E_RENDER") from exc
        result = dict(visual=visual, svg=svg, audio=audio)
        payload = (json.dumps(result, ensure_ascii=False, allow_nan=False, indent=2) + "\n").encode()
        charge(payload)
        if args.report != "-":
            stage("report", Path(args.report), payload)
    if args.report == "-":
        sys.stdout.buffer.write(payload)
