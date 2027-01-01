# VELA · Images

## Image data

String `href` links a file. `read(path)` embeds PNG, JPEG or WebP as `Bytes` (`.byteLength`) in `image` or `feImage`.

`./` and `../` resolve beside the reader, within the entry directory or `--module-root <DIR>` (required for stdin). `--no-imports` blocks file reads.

### Example · Set `embed=true` to read the file

```vela
vela! 0.9;
import {read} from "std:image";
const embed=false;
svg! "0 0 160 90" {
  image! 0 0 160 90 href=$(embed?read("./img.png"):"./img.png");
}
```
