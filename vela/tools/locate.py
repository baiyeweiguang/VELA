"""Map a compiled SVG element to its source using the matching CLI manifest."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
from xml.parsers import expat

from ..common.errors import VelaError
from ..common.sources import Source


def _checked(file, digest):
    if not file.is_file():
        raise ValueError(f"File not found: {file}")
    data = file.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"SHA-256 mismatch for {file}. Use files from the same build")
    return data


def _element(svg, origins, element_id, index, path):
    # The manifest includes text, CDATA, comments and PIs. Only start tags count
    # towards DOM children and the element indices used by preview.SourceMap.
    elements = enumerate(o for o in origins if not o["name"].startswith("!"))
    if element_id is None and index is None:
        index = 0
    if (index is not None and index < 0) or any(n < 0 for n in path):
        raise ValueError("Element and child indices must be nonnegative")
    trail = []
    target = result = None

    def start(name, attrs):
        nonlocal target, result
        i, origin = next(elements, (None, None))
        if origin is None or origin["name"] != name:
            raise ValueError("SVG element order differs from the manifest origins")
        if trail:
            trail[-1] += 1
        ids = attrs.get("id"), attrs.get("xml:id")
        if i == index or (element_id is not None and element_id in ids):
            if target is not None:
                raise ValueError(f"ID {element_id!r} is ambiguous. Use --index or specify --path from the root")
            target = trail + list(path)
        if trail == target:
            node = {"index": i, "name": name}
            if any(ids):
                node["id"] = ids[0] or ids[1]
            result = node, origin
        # Each open element has a counter for the last child seen so far.
        trail.append(-1)

    def doctype(*_):
        raise ValueError("locate does not parse DTDs")

    parser = expat.ParserCreate()
    parser.StartDoctypeDeclHandler = doctype
    parser.StartElementHandler = start
    parser.EndElementHandler = lambda name: trail.pop()
    parser.Parse(svg, True)
    if next(elements, None) is not None:
        raise ValueError("The manifest contains more element origins than the SVG")
    if target is None:
        raise ValueError(f"No element found with ID {element_id!r}" if element_id is not None else f"Element index {index} is out of range")
    if result is None:
        raise ValueError("Child index out of range. --path counts only element nodes")
    return result


def _trace(meta, origin):
    entry = meta["source"]
    if entry == "<stdin>":
        raise ValueError("locate requires a manifest compiled from a source file")
    data = _checked(Path(entry), meta["source_sha256"])
    files = {entry: Source(entry, data.decode("utf-8"))}
    if "sources" in meta:
        # A custom --module-root may place the entry several directories down.
        records = meta["sources"]
        relative = Path(records[0]["path"])
        absolute = Path(entry).resolve()
        if (not relative.parts or relative.is_absolute() or ".." in relative.parts
                or absolute.parts[-len(relative.parts):] != relative.parts
                or records[0]["sha256"] != meta["source_sha256"]):
            raise ValueError("The manifest entry file does not match its module path")
        root = absolute.parents[len(relative.parts) - 1]
        for record in records[1:]:
            file = (root / record["path"]).resolve()
            if root not in file.parents or file.suffix != ".vela":
                raise ValueError("Invalid module path in the manifest")
            data = _checked(file, record["sha256"])
            files[str(file)] = Source(str(file), data.decode("utf-8"))

    def position(file, offset):
        src = files[file]
        if type(offset) is not int or not 0 <= offset <= len(src.text):
            raise ValueError("Source offset in the manifest is out of range")
        return src.position(offset)

    # Multi-file origins have named frames. Single-file origins use [name, offset].
    if "sources" in meta:
        frames = [(c["name"], c["file"], c["offset"]) for c in origin["calls"]]
        file = origin["file"]
    else:
        frames = [(name, entry, at) for name, at in origin["calls"]]
        file = entry
    return {
        **position(file, origin["offset"]),
        "calls": [{"name": name, **position(filename, at)} for name, filename, at in frames],
    }


def locate(svg: Path, manifest: Path | None = None, *, element_id=None, index=None, path=()):
    """Resolve a zero-based element path relative to an ID, preorder index or root."""
    manifest = manifest or svg.with_suffix(".json")
    try:
        if not manifest.is_file():
            raise ValueError(f"Compiler manifest {manifest} not found. Specify it with --manifest")
        meta = json.loads(manifest.read_bytes())
        if meta["opaque"]:
            raise ValueError("Whole-document !raw-svg has no element-level source map")
        data = _checked(svg, meta["output_sha256"])
        node, origin = _element(data, meta["origins"], element_id, index, path)
        return {**node, **_trace(meta, origin)}
    except (KeyError, TypeError, IndexError, AttributeError) as exc:
        raise VelaError(0, f"Invalid compiler manifest {manifest} ({exc})", "E_LOCATE") from None
    except (OSError, ValueError, expat.ExpatError) as exc:
        raise VelaError(0, str(exc), "E_LOCATE") from None
