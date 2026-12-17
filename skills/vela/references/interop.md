# VELA · Images and JavaScript

## Embed a project image

A string `href` leaves a link. Set `embed=true` here for standalone SVG or offline HTML. No Node.js needed.

```vela
!vela 0.5;
import {read} from "std:image";
const embed=false;
svg "0 0 160 90" {
  image 0 0 160 90 href=$(embed?read("./img.png"):"./img.png");
}
```

`read` returns immutable `Bytes` with `.byteLength`. Use `href=$data` on `image` or `feImage` for automatic embedding. Supply PNG, JPEG or WebP. Paths start with `./` or `../`, relative to the source containing the call. Keep files within the entry directory or set `--module-root`. Stdin needs an explicit root. `--no-imports` disables reads and JS/npm imports.

## Call trusted code at compile time

Use `--node /absolute/path/to/node` on `check`, `build` or `export` only for trusted projects. Even `check` can execute unsandboxed module code. Manage Node.js (recommend 24), packages and lockfiles yourself.

- Import named functions after the header, e.g. `import {mean} from "npm:d3-array";` then `mean([4,8])`. Node resolves from the importing file. Scoped packages and subpaths work.
- For default exports or method chains, write a local `.mjs`, `.js` or `.cjs` wrapper. With `sharp` installed, save this as `photo.mjs`.

```js
import sharp from "sharp";
export const thumbnail = data => sharp(data).resize(160,90).png().toBuffer();
```

Add `import {thumbnail} from "./photo.mjs";` after the first import. Use `href=$(thumbnail(read("./img.png")))`. VELA waits for promises. Pass whole batches. Keep callbacks and custom classes in JavaScript. `Uint8Array` and `Buffer` transfer bytes only.

## Typed arrays

Node can send and receive `Float32Array`, `Float64Array`, `Uint16Array` and `Uint32Array`. Use finite values. In VELA, read `.length`, `.byteLength`, `[i]` or iterate with `for...of`. `Array.isArray(a)` returns false. Use `Array.from(a)` before mutation or JSON encoding.

For `mesh ...geometry`, use flat float arrays for `vertices` (XYZ) and `uv` (pairs), unsigned integer arrays for `faces` (triangles), `edges` (pairs) and `groups` (per face). Other fields may keep ordinary arrays. `std:3d` also accepts this layout and requires C++. With Three.js return `{vertices:g.attributes.position.array, faces:g.index.array}` from an indexed geometry. For PCM use [`sample`](audio.md).
