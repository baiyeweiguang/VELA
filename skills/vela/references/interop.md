# VELA · Images and JavaScript

## Image data

String `href` links a file. `read(path)` embeds PNG, JPEG or WebP as `Bytes` (`.byteLength`) in `image` or `feImage` without Node.

`./` and `../` resolve beside the reader, within the entry directory or `--module-root <DIR>` (required for stdin). `--no-imports` blocks reads and JS imports.

### Example · Set `embed=true` to read the file

```vela
!vela 0.8;
import {read} from "std:image";
const embed=false;
svg "0 0 160 90" {
  image 0 0 160 90 href=$(embed?read("./img.png"):"./img.png");
}
```

## Node imports

```text
vela check --node <ABSOLUTE_NODE_PATH> <INPUT>
import { <function> } from "<module>";
```

Trusted modules only. Even `check` runs unsandboxed code. Supply Node (24 recommended) and dependencies.

```text
import {read} from "std:image";
import {mean} from "npm:d3-array";
import {thumbnail} from "./photo.mjs";
const x=mean([4,8]);
svg { image $x 0 160 90 href=$(thumbnail(read("./img.png"))); }
```

### Example · `photo.mjs`

```js
import sharp from "sharp";
export const thumbnail = data => sharp(data).resize(160,90).png().toBuffer();
```

VELA awaits promises. `Bytes` enters Node as Buffer. Buffer or Uint8Array returns as `Bytes`. `xs.map(double)` copies value, index and array across processes for every call. `export const doubleAll = xs => xs.map(double);` batches the work.

## Meshes and PCM

Typed arrays are read-only. `Array.from(a)` makes an editable copy.

| Source | VELA use |
|---|---|
| Indexed Three.js geometry `g` | Return `{vertices:g.attributes.position.array, faces:g.index.array}` for `mesh ...geometry`. Finite floats for XYZ and UV, unsigned indices for triangles, edges and groups |
| PCM float buffer | [Audio](audio.md) `sample(pcm,rate)` for mono, `sample(pcm,rate,2)` for interleaved L,R. A whole buffer avoids a Node call per sample |
