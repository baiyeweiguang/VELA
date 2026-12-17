"""Keep project products in build/ and release/. Only clean files VELA owns."""

import json
from contextlib import suppress
from pathlib import Path

from .store import Store, atomic, digest, encode, object_names, read_index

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
        relative = Path(path.stem + "-" + digest(str(path).encode())[:12])
    # Both profiles share the entry's build directory, even on release-only runs.
    return (RELEASE if release else BUILD) / relative, BUILD / relative


def map_path(prefix, directory):
    """Both profiles keep their own lookup data inside the entry's build directory."""
    return directory / f"{prefix.parts[0]}.map.json"


def source_map(prefix, directory, filename, manifest):
    """Keep the element index and expansion tables, without the full build report."""
    fields = ("source_sha256", "output_sha256", "opaque", "sources", "inspection")
    data = {key: manifest[key] for key in fields if key in manifest}
    data["source"] = str(filename)
    data["origins"] = [row for row in manifest["origins"] if not row["name"].startswith("!")]
    return map_path(prefix, directory), encode(data)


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


def preview_store(source):
    """Read an existing project cache without creating or publishing files."""
    try:
        _, directory = paths(source, False)
        marker = directory / RECORD
        safe(marker)
        if not read_record(marker):
            return None
        safe(directory / "objects")
        safe(directory / "dep-graph.bin")
        store = Store(directory, read_only=True)
        return store if store.graph else None
    except (OSError, RuntimeError, ValueError):
        # Unsafe paths and unavailable caches must not block an ordinary preview.
        return None


def check_paths(prefix, directory, manifest):
    mapping = map_path(prefix, directory)
    for path in (directory / RECORD, directory / "objects", directory / "dep-graph.bin", mapping,
                 Path(f"{prefix}.svg"), Path(f"{prefix}.wav")):
        safe(path)
    if mapping.exists():
        expected = read_record(directory / RECORD).get(prefix.parts[0], {}).get("map")
        if not expected or not mapping.is_file() or digest(mapping.read_bytes()) != expected:
            raise ValueError(f"Refusing to overwrite an untracked or modified source map ({mapping})")
    if manifest and manifest != "-":
        path = Path(manifest).resolve()
        check_destinations([path])
        if path.is_relative_to((directory / "objects").resolve()):
            raise ValueError("The manifest cannot overwrite build records or intermediate files")


def check_destinations(destinations):
    """An explicit output must not corrupt a project's automatic lookup data."""
    # Destinations are resolved and may use the long form of a Windows 8.3 root.
    root = Path.cwd().resolve() / BUILD
    for path in destinations:
        if not path.is_relative_to(root):
            continue
        if (path.name.casefold() in (RECORD, "dep-graph.bin", "build.map.json", "release.map.json")
                or path.parent.name == "objects" and (path.parent.parent / RECORD).is_file()):
            raise ValueError(f"Output would overwrite a build record or intermediate file ({path})")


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


def remove_product(prefix, ext, checksum):
    path = Path(f"{prefix}.{ext}")
    if path.is_file() and not path.is_symlink() and digest(path.read_bytes()) == checksum:
        path.unlink()


def record(prefix, directory, report, mapping):
    marker = directory / RECORD
    directory.mkdir(parents=True, exist_ok=True)
    data = read_record(marker) or {"format": FORMAT}
    profile = prefix.parts[0]
    old = data.get(profile, {})
    files = {ext: info["sha256"] for ext, info in report.files.items()}
    files["map"] = digest(mapping[1])
    if "wav" in old and "wav" not in files:
        remove_product(prefix, "wav", old["wav"])
    data[profile] = files
    atomic(marker, encode(data))


def clean():
    # Derive paths from the record's location, never follow a path from JSON.
    safe(BUILD)
    folders = set()
    for marker in list(BUILD.rglob(RECORD)):
        if marker.is_symlink() or marker.parent == BUILD:
            continue
        directory = marker.parent
        safe(directory)
        data = read_record(marker)
        if not data:
            continue
        for profile in (BUILD, RELEASE):
            if profile.name not in data:
                continue
            prefix = profile / directory.relative_to(BUILD)
            safe(prefix.parent)
            for ext in ("svg", "wav"):
                if ext in data[profile.name]:
                    remove_product(prefix, ext, data[profile.name][ext])
            if "map" in data[profile.name]:
                remove_product(directory / profile.name, "map.json", data[profile.name]["map"])
            folders.update(prefix.parents)
        index = directory / "dep-graph.bin"
        objects = directory / "objects"
        abi, graph = read_index(index)
        if abi is not None:
            if objects.is_dir() and not objects.is_symlink():
                for name in object_names(graph):
                    obj = objects / name
                    if not obj.is_symlink() and obj.is_file():
                        obj.unlink(missing_ok=True)
                folders.add(objects)
            index.unlink()
        marker.unlink()
        folders.update(marker.parents)
    for folder in sorted(folders, key=lambda p: len(p.parts), reverse=True):
        if folder.parts:
            with suppress(OSError):
                folder.rmdir()
