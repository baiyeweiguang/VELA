# `std:image` · Embedding images

**English** · [简体中文](std-image_CN.md)

Use `read(path)` to embed a PNG, JPEG or WebP in an SVG. You can share the SVG or [export offline HTML](usage.md#media-export) without the original file. Embedding works in pure Python without Node.js or a native extension.

Save `card.vela` beside `img.png` and run `python -m vela build card.vela -o card.svg`.

```vela
!vela 0.6;
import {read} from "std:image";
const data=read("./img.png");
svg "0 0 176 106" {
  rect 0 0 176 106 fill=#173f52;
  image 8 8 160 90 href=$data;
}
```

## Image bytes

`read(path)` is the only export. It returns the original encoded file as immutable [`Bytes`](spec.md#113-image-bytes). Use `data.byteLength` for the file size in bytes.

- `href=$data` embeds the bytes as a Base64 data URI. Both `image` and `feImage` accept bytes in `href` or `xlink:href`.
- `href="./img.png"` keeps an external link. The viewer resolves it relative to the SVG.

VELA checks the format, structure and dimensions by content without decoding pixels. Each image may contain up to 100 million pixels. A viewer can still fail to decode a file that passes these checks. To resize or process images before embedding, see [Process a picture with sharp](interop.md#process-a-picture-with-sharp).

## Paths and builds

Start paths with `./` or `../`. VELA resolves them relative to the source file containing the `read` call. A library can keep images beside its own source.

The file must stay within the [project root](usage.md#multi-file-projects), which defaults to the entry file’s directory. For shared assets, choose a common parent with `python -m vela build art/card.vela --module-root .`. Programs read from stdin need an explicit `--module-root` to load images. With `--no-imports`, importing `read` still works, but calling it fails.

[Incremental builds](usage.md#editing-imported-modules) read the file again. The `images` list in the manifest records each path, SHA-256 hash, byte size, format and dimensions. The [execution budgets](usage.md#execution-budgets) apply to each image file (`--max-export-bytes`) and the complete SVG after Base64 encoding (`--max-output`).

## Python

Pass `FileModules` to allow disk access. A filename or a mapping of virtual files alone grants no disk access.

```python
from pathlib import Path
from vela import FileModules, compile_svg

path = Path("card.vela")
svg = compile_svg(path.read_text(encoding="utf-8"), filename=str(path),
                  modules=FileModules(path))
path.with_suffix(".svg").write_bytes(svg)
```
