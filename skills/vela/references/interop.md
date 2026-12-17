# VELA · Images and JavaScript

## Embed an image

Set `embed=true` to embed PNG, JPEG or WebP without Node. A string keeps the link.

```vela
!vela 0.6;
import {read} from "std:image";
const embed=false;
svg "0 0 160 90" {
  image 0 0 160 90 href=$(embed?read("./img.png"):"./img.png");
}
```

`read` returns `Bytes` with `.byteLength` for `image` or `feImage`. Paths start with `./` or `../`, relative to the file containing `read`. Stay within the entry directory or `--module-root` (required for stdin). `--no-imports` blocks reads and JS imports.

## Call JavaScript

Use `--node /absolute/path/to/node` only with trusted code. Even `check` can run unsandboxed modules. Supply Node (24 recommended) and dependencies.

Import named functions with `import {mean} from "npm:d3-array";` and call `mean([4,8])`. For default exports or callbacks use a wrapper like `photo.mjs`.

```js
import sharp from "sharp";
export const thumbnail = data => sharp(data).resize(160,90).png().toBuffer();
```

Add `import {thumbnail} from "./photo.mjs";` and use `href=$(thumbnail(read("./img.png")))`. VELA awaits promises. A returned `Buffer` or `Uint8Array` becomes `Bytes`.

Each call copies arguments across processes. With an imported `double`, `xs.map(double)` sends `(value,index,xs)` for every element. Move the loop into JS with `export const doubleAll = xs => xs.map(double);` and call `doubleAll(xs)` once in VELA.

## Meshes and PCM

JS typed arrays are read-only in VELA. Use `Array.from(a)` to edit a copy.

- For `mesh ...geometry`, return `{vertices:g.attributes.position.array, faces:g.index.array}` from indexed Three.js geometry. Use finite floats for XYZ and UV, unsigned indices for triangles, edge pairs and face groups.
- Return the whole PCM buffer from JS once. Passing a JS function to `!sound` calls Node per sample. Import [`sample`](audio.md) from `std:audio` and use `sample(pcm,rate)` for mono floats or `sample(pcm,rate,2)` for interleaved stereo (L,R).
