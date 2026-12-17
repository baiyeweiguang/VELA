"""Project-local raster resources and the SVG image embedding boundary."""

from base64 import b64encode
from hashlib import sha256
from pathlib import Path

from ..common.errors import VelaError
from ..modules import FileModules, module_path
from ..vm.binary import Bytes
from ..vm.builtins import Native
from .formats import identify

EXPORTS = {"read": Native("std:image.read")}


def _resolve(vm, path, at):
    if not isinstance(path, str):
        raise VelaError(at, "read() expects an image path string", "E_TYPE")
    files = vm.modules
    if not isinstance(files, FileModules):
        raise VelaError(at, "Image reads require file imports and a project directory", "E_IMAGE_DISABLED")
    vm.charge(at, 1 + len(path) // 64, 4 * len(path))
    # A function imported into another directory keeps its own source location.
    source = vm.sources.lookup(at)
    parent = files.entry if source is vm.sources.files[0] else Path(source.name)
    try:
        relative = module_path(files.key(parent, at), path, at, suffixes=None)
        key, name = files.resolve(relative, at, suffixes=None)
    except VelaError as exc:
        if exc.code == "E_IMPORT_NOT_FOUND":
            message = f"Expected a regular image file at {path!r}"
        else:
            message = f"Expected a relative image path inside the project, distinct from output files ({path!r})"
        raise VelaError(at, message, "E_IMAGE_PATH") from exc
    try:
        return key, name, Path(name).stat().st_size
    except OSError as exc:
        raise VelaError(at, f"Cannot resolve image {path!r}", "E_IMAGE_PATH") from exc


def _check_size(vm, size, at):
    if size > vm.limits.export_bytes:
        raise vm.exceeded(at, "export_bytes", size)


def read(vm, path, at):
    """Read a validated file under the same explicit capability as source imports."""
    key, file, size = _resolve(vm, path, at)
    _check_size(vm, size, at)
    vm.charge(at, 1 + size // 64, size + 256)
    try:
        data = vm.modules.read(file, size, at)
    except VelaError as exc:
        raise VelaError(at, f"Cannot read image {path!r}", "E_IMAGE_PATH") from exc
    if len(data) != size:
        raise VelaError(at, f"Image changed while reading {path!r}", "E_IMAGE_PATH")
    kind, width, height = identify(data, at)
    resource = {
        "path": key, "sha256": sha256(data).hexdigest(), "size": size,
        "format": kind, "width": width, "height": height,
    }
    if key in vm.image_resources and vm.image_resources[key] != resource:
        raise VelaError(at, f"Image changed during compilation ({path!r})", "E_IMAGE_PATH")
    vm.image_resources[key] = resource
    return data


def data_uri(vm, data, at):
    """Convert image Bytes directly to an output attribute, outside VM strings."""
    if not isinstance(data, Bytes):
        raise VelaError(at, "Expected image Bytes", "E_TYPE")
    _check_size(vm, len(data), at)
    vm.charge(at, 1 + len(data) // 64)
    kind, _, _ = identify(data, at)
    prefix = f"data:image/{kind};base64,"
    size = len(prefix) + 4 * ((len(data) + 2) // 3)
    if size > vm.limits.output:
        raise vm.exceeded(at, "output", size)
    vm.charge(at, 1 + size // 64, 4 * size)
    return prefix + b64encode(data).decode("ascii")
