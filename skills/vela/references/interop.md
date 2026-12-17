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

Add `import {thumbnail} from "./photo.mjs";` after the first import. Use `href=$(thumbnail(read("./img.png")))`. VELA waits for promises. Pass whole batches of plain data or bytes (`Uint8Array` or `Buffer`, bytes only). Keep callbacks and class instances inside JavaScript.
