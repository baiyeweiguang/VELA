"""Map an SVG element to its source using a project map or CLI manifest."""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path
from xml.parsers import expat

from ..common.errors import VelaError
from ..common.sources import Source
from ..incremental.project import find_map, paths
from ..provenance import describe
from ..syntax.lexer import XML_NAME


def _checked(file, digest):
    if not file.is_file():
        raise ValueError(f"File not found: {file}")
    data = file.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"SHA-256 mismatch for {file}. Use files from the same build")
    return data


def _portable_names(svg):
    # Expat's XML name tables predate XML 1.0 Fifth Edition. Structured VELA
    # output escapes < and > in values. Skip quoted values, comments and CDATA
    # and touch only the target of each PI. Expat still validates the document.
    names = re.compile(rf'''"[^"]*"|'[^']*'|({XML_NAME.pattern})''')

    def encode(match):
        name = match[1]
        # Reserve the leading underscore so a literal name cannot alias an escape.
        if name is None or (name.isascii() and not name.startswith("_")):
            return match[0]
        return "_" + name.encode().hex()

    def tag(match):
        text = match[0]
        if text.startswith("<!"):
            return text
        return names.sub(encode, text, count=1 if text.startswith("<?") else 0)

    return re.sub(r"<!--.*?-->|<!\[CDATA\[.*?\]\]>|<\?.*?\?>|<[^<>]*>", tag, svg.decode(), flags=re.S)


def _element(svg, origins, element_id, index, path, *, portable=False):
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
        if portable and name.startswith("_"):
            name = bytes.fromhex(name[1:]).decode()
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
    try:
        parser.Parse(svg, True)
    except expat.ExpatError as exc:
        if portable or svg.isascii() or exc.code != expat.errors.codes[expat.errors.XML_ERROR_INVALID_TOKEN]:
            raise
        return _element(_portable_names(svg), origins, element_id, index, path, portable=True)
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
        # --no-imports still permits standard modules. With no file resolver
        # the only record stores the original CLI input, even an absolute path.
        if len(records) == 1 and records[0]["path"] == entry:
            relative = Path(absolute.name)
        if (not relative.parts or relative.is_absolute() or ".." in relative.parts
                or absolute.parts[-len(relative.parts):] != relative.parts
                or records[0]["sha256"] != meta["source_sha256"]):
            raise ValueError("The manifest entry file does not match its module path")
        root = absolute.parents[len(relative.parts) - 1]
        for record in records[1:]:
            module = Path(record["path"])
            if module.anchor or ".." in module.parts:
                raise ValueError("Invalid module path in the manifest")
            file = (root / module).resolve()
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
    try:
        project = find_map(svg) if manifest is None else None
        if project:
            manifest, product = project
            meta = json.loads(_checked(manifest, product["map"]))
            _, directory = paths(meta["source"], False)
            if directory != manifest.parent or meta["output_sha256"] != product["svg"]:
                raise ValueError(f"Source map {manifest} does not match the build record")
        else:
            manifest = manifest or svg.with_suffix(".json")
            if not manifest.is_file():
                raise ValueError(f"Compiler manifest {manifest} not found. Specify it with --manifest")
            meta = json.loads(manifest.read_bytes())
        if meta["opaque"]:
            raise ValueError("Whole-document !raw-svg has no element-level source map")
        data = _checked(svg, meta["output_sha256"])
        node, origin = _element(data, meta["origins"], element_id, index, path)
        return describe({**node, **_trace(meta, origin)}, meta.get("inspection"), node["index"])
    except (KeyError, TypeError, IndexError, AttributeError) as exc:
        raise VelaError(0, f"Invalid compiler manifest {manifest} ({exc})", "E_LOCATE") from None
    except (OSError, ValueError, expat.ExpatError) as exc:
        raise VelaError(0, str(exc), "E_LOCATE") from None
