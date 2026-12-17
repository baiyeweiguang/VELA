# 编译期图片与 JavaScript

[English](interop.md) · **简体中文**

嵌入图片直接用 `std:image`。要在编译期调用 JavaScript 或 npm 函数，再启用 Node.js。查看 SVG 无需 Node.js。

## 嵌入本地图片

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

`read` 以不可变的 `Bytes` 返回原始文件，可用 `data.byteLength` 查看字节数。`image` 或 `feImage` 的 `href` 会把这些字节转换成 Base64 数据 URI，也可导出离线 HTML。写成字符串 `href="./img.png"` 则保留外部链接。

- 支持 PNG、JPEG 和 WebP，每张图片最多 1 亿像素。VELA 根据文件内容检查基本结构与尺寸，不解码像素。即使检查通过，查看器解码时仍可能出错。
- 路径以 `./` 或 `../` 开头，相对于写下 `read` 调用的源文件解析。库可以把配套图片放在自己的目录。
- 项目根目录默认为入口文件所在目录。若共享图片在其他目录，指定共同的上级目录，如 `python -m vela build art/card.vela --module-root .`。从标准输入编译时必须显式指定根目录。`--no-imports` 禁止文件导入、JavaScript 和 npm 导入以及图片读取。

## 调用具名函数

**仅对可信的项目及依赖使用 `--node`。** 即使执行 `check`，模块代码也可能以当前用户权限运行。Node 进程没有沙箱隔离。`--module-root` 约束 VELA 查找文件的范围，无法限制 Node 访问文件系统、网络或启动其他进程。

建议使用 Node.js 24，或其他支持 `node:module` 中 `registerHooks` 的版本（22 系列至少 22.15，23 系列至少 23.5）。运行环境、依赖包和锁文件由你或 Agent 管理。VELA 不探测或安装 Node，也不安装依赖。仅在链接 JavaScript 导入时启动 Node，每次编译共用一个进程。

在项目中运行 `npm install --save-exact d3-array@3.2.4`，将下例保存为 `dots.vela`。竖线标出横坐标的平均值 50。

```vela
!vela 0.6;
import {mean} from "npm:d3-array";
const xs=[12,42,61,85], x=mean(xs);
svg "0 0 100 32" {
  line $x 2 $x 30 stroke=#e86f47;
  for(const p of xs){ circle $p 16 4 fill=#197b92; }
}
```

把示例路径替换为 Node 可执行文件的绝对路径。只有 `check`、`build`、`export` 接受 `--node`。

```bash
python -m vela check dots.vela --node /absolute/path/to/node --json-errors
python -m vela build dots.vela --node /absolute/path/to/node -o dots.svg
```

- 本地模块用以 `.js`、`.mjs` 或 `.cjs` 结尾的相对路径，如 `from "./photo.mjs"`。
- Node 从发起导入的 VELA 文件出发，按包的导出规则解析 `npm:package` 或 `npm:@scope/package/subpath`。JavaScript 文件内的包名不加 `npm:`。
- VELA 导入具名函数。默认导入、链式调用和回调放进 JavaScript 包装函数。

## 用 sharp 处理图片

在项目中运行 `npm install --save-exact sharp@0.34.5`。把下列包装函数保存为 `photo.mjs`，与 `img.png` 放在同一目录。

```js
import sharp from "sharp";

export function thumbnail(data) {
  return sharp(data).resize(160, 90).grayscale().png().toBuffer();
}
```

在同一目录保存 `thumb.vela`。VELA 自动等待返回的 Promise，将处理后的 PNG 直接嵌入 SVG。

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

## 网格与 PCM

把 Three.js 返回的网格数组直接交给 VELA。运行 `npm install --save-exact three@0.180.0`，将下列代码保存为 `scene.mjs`。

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

在同一目录保存 `scene.vela`。每三个索引构成一个三角形。[`sample`](std-audio_CN.md#信号源与单位) 的第三个参数 `2` 表示左右声道交错排列，左声道在前。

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

运行 `python -m vela build scene.vela --node /绝对路径/node` 生成 SVG 和 WAV。绘制这个[网格](spec_CN.md#94-网格消隐和光照)无需 C++ 扩展。导入 [`std:3d`](std-3d_CN.md) 时需要该扩展。

## Python

显式传入 `FileModules` 才能读取磁盘。只给出 `filename` 或虚拟 VELA 文件映射不会开放磁盘访问。编译 `card.vela` 时可省略 `node`。

```python
from pathlib import Path
from vela import Compiler, FileModules

path = Path("thumb.vela")
vm = Compiler(path.read_text(encoding="utf-8"), filename=str(path),
              modules=FileModules(path), node="/absolute/path/to/node")
svg = vm.compile(svg_only=True)
```

`compile_svg` 和 `compile_media` 支持相同选项。可用 `FileModules(path, root=...)` 扩大项目根目录范围。

## 数据、限制与增量构建

VELA 跨进程复制参数和返回值。若 `f` 是导入的 JS 函数，`xs.map(f)` 每次调用都会传递 `(value,index,xs)`，其中包含整个数组。建议一次传入数组，在 JS 内部循环。音频也可以像上例那样一次返回整段 PCM，交给 `sample` 播放。把 JS 函数直接传给 `!sound` 会让每个采样点都调用一次 Node。

| 数据 | VELA 和 Node 之间可传递的内容 |
| --- | --- |
| 普通值 | `null`、布尔值、有限数、字符串、稠密数组和只含可枚举数据属性的普通对象。不支持循环引用、`__proto__`、`undefined`、自定义类实例和回调。 |
| 字节 | Node 收到的 `Bytes` 是 `Buffer`，返回的 `Buffer` 或 `Uint8Array` 只保留字节。需要同时传递尺寸时，返回 `{data, width, height}`。 |
| [JS 类型化数组](spec_CN.md#114-javascript-函数) | 坐标和 PCM 用有限浮点数，网格索引用无符号整数。这些数组在 VELA 中只读。用 `Array.from(a)` 获取可编辑的副本。 |

- 每次导入或调用的超时为 30 秒。单向传输上限为 128 层嵌套、1,000,000 个值（每个类型化数组算一个值）、16 MiB 元数据和 128 MiB 二进制数据。
- VELA 的[执行预算](usage_CN.md#执行预算)限制数据传输，不跟踪 Node 内部指令数和堆内存。`--max-array` 限制每个类型化数组的元素个数。`--max-export-bytes` 限制图片文件和二进制传输大小。嵌入图片按 Base64 编码后的大小计入 `--max-output`。
- Node 的标准输出和标准错误会被丢弃。可用 `--json-errors` 查看异常的 `javascript_stack`（如有）。
- [增量构建](usage_CN.md#修改导入的模块)会重新执行 JavaScript 调用和图片读取。清单记录直接导入的 JavaScript 模块和 `std:image` 读取的图片。请固定依赖版本，单独跟踪间接依赖和其他输入。VELA 的 `--seed` 不影响 JavaScript 的 `Math.random()`。
