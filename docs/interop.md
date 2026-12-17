# Images and JavaScript at compile time

**English** · [简体中文](interop_CN.md)

Embed pictures with `std:image`. Enable Node.js to call JavaScript or npm functions during compilation. Viewing the SVG requires no Node.js.

## Embed a local image

Save `card.vela` beside `img.png`. Run `python -m vela build card.vela -o card.svg`.

```vela
!vela 0.6;
import {read} from "std:image";
const data=read("./img.png");
svg "0 0 176 106" {
  rect 0 0 176 106 fill=#173f52;
  image 8 8 160 90 href=$data;
}
```

`read` returns the original encoded file as immutable `Bytes`. Check its size with `data.byteLength`. The `href` of `image` or `feImage` converts those bytes to a Base64 data URI, also suitable for offline HTML. A string like `href="./img.png"` stays an external link.

- Supply PNG, JPEG or WebP up to 100,000,000 pixels. VELA checks the file structure and dimensions by content, without decoding pixels. A successful check cannot guarantee that a viewer will decode the image.
- Start paths with `./` or `../`. They resolve from the source file containing the `read` call. A library can keep its own assets beside it.
- The entry file's directory is the default project root. For shared assets outside it, use a common parent, e.g. `python -m vela build art/card.vela --module-root .`. Stdin requires an explicit root. `--no-imports` blocks file imports, JavaScript and npm imports, and image reads.

## Call a named function

**Use `--node` only for trusted projects and dependencies.** Even `check` can run module code with your privileges. Node runs without a sandbox. `--module-root` restricts VELA file lookups and cannot limit Node's filesystem, network or process access.

Use Node.js 24 or a version with `registerHooks` in `node:module` (22.15+ on Node 22, 23.5+ on Node 23). You or your agent manage Node, packages and lockfiles. VELA never locates or installs Node automatically. A compilation starts one Node process only if it imports JavaScript.

For a dot plot, install `d3-array` in the project with `npm install --save-exact d3-array@3.2.4` and save `dots.vela`. The vertical line marks the mean at x=50.

```vela
!vela 0.6;
import {mean} from "npm:d3-array";
const xs=[12,42,61,85], x=mean(xs);
svg "0 0 100 32" {
  line $x 2 $x 30 stroke=#e86f47;
  for(const p of xs){ circle $p 16 4 fill=#197b92; }
}
```

Replace the path below with the absolute path of the Node executable. Only `check`, `build` and `export` accept `--node`.

```bash
python -m vela check dots.vela --node /absolute/path/to/node --json-errors
python -m vela build dots.vela --node /absolute/path/to/node -o dots.svg
```

- Local modules use relative paths ending in `.js`, `.mjs` or `.cjs`, e.g. `from "./photo.mjs"`.
- Node resolves `npm:package` or `npm:@scope/package/subpath` from the importing VELA file, respecting package exports. Omit `npm:` inside JavaScript.
- Import named functions. Wrap default imports, method chains and callbacks in JavaScript.

## Process a picture with sharp

Run `npm install --save-exact sharp@0.34.5` in the project. Save this wrapper as `photo.mjs` alongside `img.png`.

```js
import sharp from "sharp";

export function thumbnail(data) {
  return sharp(data).resize(160, 90).grayscale().png().toBuffer();
}
```

Save `thumb.vela` in that directory. VELA waits for the returned promise. The resulting PNG goes straight into the SVG.

```vela
!vela 0.6;
import {read} from "std:image";
import {thumbnail} from "./photo.mjs";
const data=thumbnail(read("./img.png"));
svg "0 0 160 90" { image 0 0 160 90 href=$data; }
```

```bash
python -m vela build thumb.vela --node /absolute/path/to/node -o thumb.svg
```

## Meshes and PCM

Pass Three.js geometry arrays directly to VELA. Run `npm install --save-exact three@0.180.0` and save `scene.mjs`.

```js
import {BoxGeometry} from "three";

export function cube() {
  const g = new BoxGeometry(2, 2, 2);
  return {vertices: g.attributes.position.array, faces: g.index.array};
}

export function chord(rate) {
  const pcm = new Float32Array(rate);
  for (let i = 0; i < rate / 2; i++) {
    const t = 2 * Math.PI * i / rate;
    pcm[2*i] = .1 * Math.sin(440 * t);
    pcm[2*i+1] = .1 * Math.sin(660 * t);
  }
  return pcm;
}
```

Save `scene.vela` alongside it. Each triangle uses three indices. For [`sample`](std-audio.md#sources-and-units), `2` means interleaved stereo (left, right).

```vela
!vela 0.6;
import {cube,chord} from "./scene.mjs";
import {sample} from "std:audio";
const geometry=cube(), tone=sample(chord(sampleRate),sampleRate,2);
svg "0 0 160 120" {
  !space3d eye="3 2 5" light="2 4 3" {
    mesh ...geometry fill=#178a97;
  }
  !sound 500ms $tone;
}
```

Run `python -m vela build scene.vela --node /absolute/path/to/node` for SVG and WAV. The [mesh](spec.md#94-mesh-visibility-and-lighting) needs no C++ extension. Importing [`std:3d`](std-3d.md) requires one.

## Python

Pass `FileModules` explicitly for disk access. A `filename` or a mapping of virtual VELA files alone grants no disk access. Omit `node` for `card.vela`.

```python
from pathlib import Path
from vela import Compiler, FileModules

path = Path("thumb.vela")
vm = Compiler(path.read_text(encoding="utf-8"), filename=str(path),
              modules=FileModules(path), node="/absolute/path/to/node")
svg = vm.compile(svg_only=True)
```

`compile_svg` and `compile_media` accept the same options. Use `FileModules(path, root=...)` for a wider project root.

## Data, limits and rebuilds

VELA copies arguments and results between processes. For an imported JS function, `xs.map(f)` sends `(value,index,xs)` on every call. Pass the whole array to JS and run the loop there. For audio, return one PCM buffer and use `sample` as above. Passing a JS function directly to `!sound` calls Node once per sample.

| Data | What crosses between VELA and Node |
| --- | --- |
| Values | `null`, booleans, finite numbers, strings, dense arrays and plain objects with enumerable data properties. Cycles, `__proto__`, `undefined`, custom class instances and callbacks are unsupported. |
| Bytes | Node receives `Bytes` as a `Buffer`. A returned `Buffer` or `Uint8Array` transfers only its bytes. Return `{data, width, height}` to include dimensions. |
| [JS typed arrays](spec.md#114-javascript-functions) | Use finite floats for coordinates and PCM, unsigned integers for indices. These are read-only in VELA. Use `Array.from(a)` to edit a copy. |

- Each import or call times out after 30 seconds. Each direction allows 128 levels of nesting, 1,000,000 values (one per typed array), 16 MiB of metadata and 128 MiB of binary data.
- VELA's [budgets](usage.md#execution-budgets) cover transfers. They cannot meter instructions or heap use in Node. `--max-array` limits elements per typed array. `--max-export-bytes` limits images and binary transfers. Embedded images count toward `--max-output` after Base64 encoding.
- Use `--json-errors` to see `javascript_stack` when available. Node's standard output and error streams are discarded.
- [Incremental builds](usage.md#editing-imported-modules) rerun JavaScript calls and image reads. A manifest records direct JavaScript imports and files read with `std:image`. Pin versions and track transitive dependencies and other inputs separately. VELA's `--seed` does not seed JavaScript's `Math.random()`.
