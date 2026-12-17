# `std:image` · 图片标准库

[English](std-image.md) · **简体中文**

用 `read(path)` 将 PNG、JPEG 或 WebP 嵌入 SVG。分享 SVG 或[导出离线 HTML](usage_CN.md#音画导出) 时无需附带原图。纯 Python 编译器即可完成，无需 Node.js 或原生扩展。

把 `card.vela` 和 `img.png` 放在同一目录，运行 `python -m vela build card.vela -o card.svg`。

```vela
!vela 0.6;
import {read} from "std:image";
const data=read("./img.png");
svg "0 0 176 106" {
  rect 0 0 176 106 fill=#173f52;
  image 8 8 160 90 href=$data;
}
```

## 图片字节

`std:image` 只导出 `read(path)`。它以不可变的 [`Bytes`](spec_CN.md#113-图片字节) 返回原始文件的编码数据。用 `data.byteLength` 获取文件字节数。

- `href=$data` 将图片以 Base64 数据 URI 嵌入 SVG。`image` 和 `feImage` 的 `href` 或 `xlink:href` 都接受图片字节。
- `href="./img.png"` 保留外部链接。查看器相对于 SVG 解析这个路径。

VELA 根据文件内容检查格式、结构和尺寸，不解码像素。每张图片最多 1 亿像素。即使检查通过，查看器解码时仍可能出错。若要在嵌入前缩放或处理图片，参见[用 sharp 处理图片](interop_CN.md#用-sharp-处理图片)。

## 路径与构建

路径以 `./` 或 `../` 开头，相对于写下 `read` 调用的源文件解析。库可以把配套图片放在自己的目录。

文件必须位于[项目根目录](usage_CN.md#编译多文件项目)内，默认是入口文件所在目录。若图片由多个目录共享，可用 `python -m vela build art/card.vela --module-root .` 指定共同的上级目录。从标准输入编译时，读取图片须显式指定 `--module-root`。使用 `--no-imports` 时仍能导入 `read`，但调用会报错。

[增量构建](usage_CN.md#修改导入的模块)会重新读取图片。构建清单的 `images` 列表记录每张图片的路径、SHA-256 摘要、字节数、格式和尺寸。[执行预算](usage_CN.md#执行预算)中的 `--max-export-bytes` 限制单张图片的文件大小，`--max-output` 限制 Base64 编码后整个 SVG 的大小。

## Python

显式传入 `FileModules` 才能读取磁盘。仅提供文件名或虚拟文件映射不会开放磁盘访问。

```python
from pathlib import Path
from vela import FileModules, compile_svg

path = Path("card.vela")
svg = compile_svg(path.read_text(encoding="utf-8"), filename=str(path),
                  modules=FileModules(path))
path.with_suffix(".svg").write_bytes(svg)
```
