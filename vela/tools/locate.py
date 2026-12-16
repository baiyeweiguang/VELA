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
        raise ValueError(f"找不到文件 {file}")
    data = file.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"{file} 与编译清单的 SHA-256 不一致，请使用同一次编译的文件")
    return data


def _element(svg, origins, element_id, index, path):
    # The manifest includes text, CDATA, comments and PIs. Only start tags count
    # towards DOM children and the element indices used by preview.SourceMap.
    elements = enumerate(o for o in origins if not o["name"].startswith("!"))
    if element_id is None and index is None:
        index = 0
    if (index is not None and index < 0) or any(n < 0 for n in path):
        raise ValueError("元素编号和子元素下标不能为负数")
    trail = []
    target = result = None

    def start(name, attrs):
        nonlocal target, result
        i, origin = next(elements, (None, None))
        if origin is None or origin["name"] != name:
            raise ValueError("SVG 元素顺序与清单 origins 不一致")
        if trail:
            trail[-1] += 1
        ids = attrs.get("id"), attrs.get("xml:id")
        if i == index or (element_id is not None and element_id in ids):
            if target is not None:
                raise ValueError(f"ID {element_id!r} 不唯一，请使用 --index 或从根指定 --path")
            target = trail + list(path)
        if trail == target:
            node = {"index": i, "name": name}
            if any(ids):
                node["id"] = ids[0] or ids[1]
            result = node, origin
        # Each open element has a counter for the last child seen so far.
        trail.append(-1)

    def doctype(*_):
        raise ValueError("locate 不解析 DTD")

    parser = expat.ParserCreate()
    parser.StartDoctypeDeclHandler = doctype
    parser.StartElementHandler = start
    parser.EndElementHandler = lambda name: trail.pop()
    parser.Parse(svg, True)
    if next(elements, None) is not None:
        raise ValueError("清单 origins 包含多余的元素")
    if target is None:
        raise ValueError(f"找不到 ID {element_id!r}" if element_id is not None else f"元素编号 {index} 越界")
    if result is None:
        raise ValueError("子元素路径越界，--path 只计算元素节点")
    return result


def _trace(meta, origin):
    entry = meta["source"]
    if entry == "<stdin>":
        raise ValueError("locate 需要从源码文件编译的清单")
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
            raise ValueError("清单中的入口文件与模块路径不一致")
        root = absolute.parents[len(relative.parts) - 1]
        for record in records[1:]:
            file = (root / record["path"]).resolve()
            if root not in file.parents or file.suffix != ".vela":
                raise ValueError("清单中的模块路径无效")
            data = _checked(file, record["sha256"])
            files[str(file)] = Source(str(file), data.decode("utf-8"))

    def position(file, offset):
        src = files[file]
        if type(offset) is not int or not 0 <= offset <= len(src.text):
            raise ValueError("清单中的源码偏移越界")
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
            raise ValueError(f"找不到编译清单 {manifest}，请用 --manifest 指定")
        meta = json.loads(manifest.read_bytes())
        if meta["opaque"]:
            raise ValueError("整文 !raw-svg 没有元素级源码映射")
        data = _checked(svg, meta["output_sha256"])
        node, origin = _element(data, meta["origins"], element_id, index, path)
        return {**node, **_trace(meta, origin)}
    except (KeyError, TypeError, IndexError, AttributeError) as exc:
        raise VelaError(0, f"无效的编译清单 {manifest} ({exc})", "E_LOCATE") from None
    except (OSError, ValueError, expat.ExpatError) as exc:
        raise VelaError(0, str(exc), "E_LOCATE") from None
