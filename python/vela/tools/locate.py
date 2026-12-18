"""Map an SVG element to its source using a project map or CLI manifest."""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path
from xml.parsers import expat

from ..common.errors import VelaError
from ..common.sources import Source

from ..provenance import describe
# XML 1.0 Fifth Edition, NameStartChar and NameChar (without ':').
START = (
    r"A-Z_a-z\xc0-\xd6\xd8-\xf6\xf8-\u02ff\u0370-\u037d\u037f-\u1fff"
    r"\u200c-\u200d\u2070-\u218f\u2c00-\u2fef\u3001-\ud7ff\uf900-\ufdcf"
    r"\ufdf0-\ufffd\U00010000-\U000effff"
)
REST = START + r".0-9\xb7\u0300-\u036f\u203f-\u2040\-"
NCNAME = f"[{START}][{REST}]*"
QNAME = re.compile(f"{NCNAME}(?::{NCNAME})?")
XML_NAME = re.compile(f"[:{START}][:{REST}]*")


BUILD = Path("build")
RELEASE = Path("release")
RECORD = "vela-products.json"
FORMAT = "vela-products-1"


def paths(source, release):
    path = Path(source).resolve()
    if path.stem in ("", ".", ".."):
        raise ValueError("The entry filename must provide a valid project name")
    try:
        # Resolving the source can expand a Windows 8.3 name in the project root.
        relative = path.relative_to(Path.cwd().resolve()).with_suffix("")
    except ValueError:
        relative = Path(path.stem + "-" + hashlib.sha256(str(path).encode()).hexdigest()[:12])
    # Both profiles share the entry's build directory, even on release-only runs.
    return (RELEASE if release else BUILD) / relative, BUILD / relative


def map_path(prefix, directory):
    """Both profiles keep their own lookup data inside the entry's build directory."""
    return directory / f"{prefix.parts[0]}.map.json"


def safe(path):
    if any(p.is_symlink() for p in (path, *path.parents)):
        raise ValueError(f"Build paths cannot contain a symbolic link ({path})")


def read_record(marker):
    try:
        # The record contains at most six product hashes. Ignore unrelated
        # files, pipes and oversized metadata when probing for a prior build.
        if not marker.is_file() or marker.stat().st_size > 4096:
            return {}
        data = json.loads(marker.read_bytes())
        if data.get("format") == FORMAT and all(
            isinstance(data.get(name, {}), dict) for name in ("build", "release")
        ):
            return data
    except (OSError, ValueError, AttributeError, RecursionError):
        pass
    return {}


def find_map(svg):
    """Resolve a project product by path, never following filenames from its record."""
    absolute = svg.absolute()
    root = Path.cwd()
    # Accept both spellings of the root. Keep the SVG path intact for safe().
    if not absolute.is_relative_to(root):
        root = root.resolve()
    try:
        path = absolute.relative_to(root)
    except ValueError:
        return None
    if (len(path.parts) < 2 or Path(path.parts[0]) not in (BUILD, RELEASE)
            or path.suffix != ".svg" or ".." in path.parts):
        return None
    profile = BUILD if Path(path.parts[0]) == BUILD else RELEASE
    entry = path.relative_to(profile).with_suffix("")
    directory = BUILD / entry
    marker = directory / RECORD
    mapping = map_path(profile / entry, directory)
    safe(path)
    safe(marker)
    safe(mapping)
    product = read_record(marker).get(profile.name, {})
    if "map" not in product:
        if mapping.exists():
            raise ValueError(f"No matching build record for {mapping}. Specify --manifest")
        return None
    return mapping, product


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
        if len(records) == 1:
            # Single-source manifests are portable with their checked entry.
            files[records[0]["path"]] = files[entry]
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

    # Legacy single-file manifests use [name, offset] instead of named frames.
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
