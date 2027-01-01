# VELA 编译器使用说明

[English](usage.md) · **简体中文**

用 `check` 验证程序，`build` 保存程序，`run` [执行脚本](#脚本)，`export` 导出媒体。按不同时间、状态、相机和视口反复观察同一作品，见[原生帧与共享修订](scene_CN.md)。

## 安装与首次构建

安装[稳定版 Rust 和 Cargo](https://rustup.rs/)，在仓库根目录运行以下命令。导出 MP4 还需将 FFmpeg 加入 `PATH`。

```bash
cargo install --path crates/vela-cli --locked
```

如需仅在本地构建，执行 `cargo build --release -p vela-cli --locked` 后运行 `target/release/vela`（Windows 上为 `vela.exe`）。CLI 随附 `std:io`、`std:3d`、`std:audio` 和 `std:image`，无需另行安装。

如需 [Python 接口](#python-接口)，使用 Python 3.10 或更高版本运行 `python -m pip install .`。pip 通过 maturin 构建同一个 Rust 编译器。也可直接用 pip 安装匹配当前平台和 Python 版本的 `vela-svg` wheel，无需安装 Rust。安装后，`vela` 和 `python -m vela` 都可调用同一套命令行工具。

将下面的程序保存为 `dots.vela`。有关语法和 SVG 映射，参见[语言规范](spec_CN.md)。

```vela
vela! 0.9;
const points=[
  {id:"left",   x:10, r:4},
  {id:"middle", x:30, r:5},
  {id:"right",  x:50, r:6}
];
svg! "0 0 60 40" {
  for (const p of points) {
    circle! $p.x 20 $p.r id=$p.id fill=#197b92;
  }
}
```

```bash
vela check dots.vela --strict-refs --strict-svg
vela build dots.vela
vela export build/dots.vprog -o dots.png
vela export dots.vela
vela locate build/dots.svg --id middle
```

前两条命令检查绘图并写出 `build/dots.vprog`，接着分别导出 PNG 和项目 SVG。把中间圆的 `x` 改为 `32`，再运行 `vela export dots.vela`。`locate` 可以查到提供坐标的源码表达式。

`.vprog` 保存编译后的指令、模块图与 VELA 源码，时间和输入参数留到使用时绑定。文件不包含渲染帧、图片或音频。修改 VELA 源码后需重新构建。移动程序时请保留外部资源，可用 `--module-root` 指定资源根目录。只打开可信程序。

`build` 和 `link` 可以保存[宿主函数](spec_CN.md#宿主函数)声明。CLI 不会自动加载脚本或动态库，执行需要绑定的程序请用 SDK。旧版 JavaScript 导入和依赖它的包已停用。改写源码并重新构建。`svg!` 内的 `script!` 由支持脚本的查看器执行。

`vela! 0.9;` 记录源码版本，所有版本遵循同一套语言规则。

## 双立方体信标

在仓库根目录用完整版运行[入口](../examples/beacon/main.vela)和[组件](../examples/beacon/parts.vela)。两边都按源码顺序收集两盏灯和一个网格。左边调用 `d3.scene`，右边调用用户定义的 `beacon.scene`，它把 `children` 传给同一个投影函数，再登记声音。`orbit:90*time` 随时间改变视角，`camera=$right` 传递当前视图。底板片段 `pad` 只创建一次，在两个坐标系里分别发射。

```bash
vela check examples/beacon/main.vela --strict-refs --strict-svg
vela export examples/beacon/main.vela --start 0.5 -o beacon.svg
vela build --unit examples/beacon/main.vela -o main.vprog
vela build --unit examples/beacon/parts.vela -o parts.vprog
vela link main.vprog parts.vprog -o beacon.vprog
vela export beacon.vprog --no-imports -o beacon.wav
vela export beacon.vprog --no-imports --fps 24 -o beacon.mp4
```

`--start 0.5` 取单帧，SVG 中右侧光环亮起。两个独立单元按模块名链接成 `beacon.vprog`，这个作品只需该包就能继续导出。WAV 是 1 秒的 48 kHz 立体声，短音在第 24000 个采样帧开始，持续 4800 帧。最后一条命令需要 FFmpeg，生成 24 帧视频。光环最亮时对应从 0 开始的第 12 帧。

## 脚本

[问候脚本](../examples/greet/main.vela)通过命名空间调用[本地函数](../examples/greet/messages.vela)。用完整版或精简版在仓库根目录运行下面的命令。两次 `run` 都输出 `Hello, Ada & Lin!` 并以 0 退出。

```bash
vela run examples/greet/main.vela -- Ada Lin
vela build --unit examples/greet/main.vela -o greet.vprog
vela build --unit examples/greet/messages.vela -o messages.vprog
vela link greet.vprog messages.vprog -o hello.vprog
vela run hello.vprog -- Ada Lin
```

只需脚本和静态二维 SVG 时，可用 `cargo build --locked -p vela-cli --no-default-features` 构建精简版。将命令中的 `vela` 换成 `target/debug/vela`。精简版能编译和链接信标，但缺少声音、三维投影和光栅渲染实现。请求这些能力会报 `E_UNSUPPORTED`。把链接包交给完整版导出即可。


将下列代码保存为 `script.vela`。两次 `run` 都会打印 `one two`，退出码为 0。

```vela run
vela! 0.9;
import {println} from "std:io";
export function main(args){
  println(args.join(" "));
}
```

```bash
vela run script.vela -- one two
vela build script.vela -o script.vprog
vela run script.vprog -- one two
```

用 shell 引号保留空格和空参数，例如 `-- "one two" "" --help`。VELA 将 `--` 后的字符串原样放入一个数组传给入口，没有参数时传空数组。返回值应为 0 到 255 的整数。执行到函数末尾、`return;` 或返回 `undefined` 均表示 0，其余返回值报 `E_TYPE`。

文件顶层遵循[库的声明规则](spec_CN.md#112-初始化和调用)。只有 `run` 启动入口文件导出的普通函数 `main`。入口缺失或类型不符报 `E_MODULE`，重名报 `E_NAME`。各依赖在入口之前初始化一次。`check` 检查并初始化模块，不启动脚本。`build` 和 `link` 只保存程序。脚本无需画布。`run` 禁用图片和音频文件读取。

`println(value)` 按常规规则将值转成文本并追加换行符 LF。它仅在 `main` 及其调用的函数内可用，在初始化或媒体导出中调用会报错。`--max-output` 按 UTF-8 字节计数，包含 LF。函数返回合法退出码后，CLI 才写出缓冲内容，非零退出码也会写出。VM 出错时丢弃缓冲内容。写入或刷新失败时，CLI 向标准错误报告 `E_STDOUT`，以 1 退出。已写出的字节可能保留。

## 参数与验证

```bash
vela check examples/verification/geometry.vela --param N=24
vela check examples/verification/ring.vela --manifest checks.json
vela export examples/verification/relay.vela -o relay.svg
vela export examples/verification/ring.vela --start .5 -o ring.png
```

[双轨示例](../examples/verification/relay.vela) 在两个 `g` 中复用同一个宏。每组都有自己的 `lamp`，分别用 `@upper.lamp` 和 `@lower.lamp` 观察。`verify! artifact` 验证导出的 SVG 在两秒内始终保持间距，并检查两盏灯在第 1 秒的横坐标。

`--state '{"speed":3}'` 和 `--camera '{"eye":[4,0,10]}'` 接收 JSON 对象。源码中的 `state` 和 `camera` 及其嵌套数据均为只读。相机可读取 `eye`、`target`、`up`、`near`、`far`，宿主显式传入的字段覆盖对应的三维相机设置。

可重复使用 `--param NAME=NUMBER` 绑定多个输入。Python 中向 `Compiler` 传入 `params={"N":24}`。清单的 `verification` 字段列出输入、命题、判定和源码位置。发现反例时停止编译。用 `check` 检查全部命题，包括音频和 WAV，详见[验证规范](verification_CN.md)。

使用相同的构建选项配合 `--baseline checks.json` 可复核先前的清单。`--max-verification-steps 2M` 设置每轮证明的独立预算。

`check` 在 SVG 断言失败时会尽量给出反例时刻、对象 ID 和源码位置。用 `--json-errors` 读取结构化诊断。

## 编译多文件项目

用入口文件编译完整作品。示例[夜风铃](../examples/modules/main.vela)用 `import { chime } from chimes;` 导入[绘图宏](../examples/modules/chimes.vela)，用 `import { play as melody } from music;` 导入[配乐](../examples/modules/music.vela)。两者共享同一张音符表。

`from music` 等价于 `from "./music.vela"`，只查找当前源文件同目录下的 `music.vela`。跨目录或文件名含连字符时写完整相对路径，如 `from "../audio/wind-bell.vela"`。详见[模块](spec_CN.md#11-模块)。

编译器可并行解析独立的库。使用 `--jobs 1` 串行编译，或用 `-j4` 同时编译最多四个模块。默认按可用 CPU 数量调度，最多八路。模块初始化和诊断保留源码顺序。

```bash
vela check examples/modules/music.vela
vela check examples/modules/main.vela --strict-refs --strict-svg
vela export examples/modules/main.vela --start 1 -o chimes.png
```

文件输入默认以入口所在目录为模块根。项目跨目录时，使用 `--module-root .` 允许访问当前目录内的文件。编译器会检查实际路径，拒绝越界的符号链接、绝对导入路径、网络地址与输出文件冲突。标准输入默认关闭文件导入，显式指定 `--module-root` 时从该目录解析入口的相对路径。`--no-imports` 禁止文件导入和图片读取。

通过标准输入编译、启用 `--no-imports` 或在 Python 调用中省略 `modules` 时，仍可导入标准模块。标准模块不占用文件数、文件导入深度和依赖源码字节预算，函数执行仍计入计算和分配预算。

[`std:image`](std-image_CN.md) 可直接嵌入 PNG、JPEG 和 WebP。导入 `read` 不需要文件权限，调用时才需要。

链接时，编译器检查入口及所有依赖中对 [`std:audio`](std-audio_CN.md) 和 [`std:3d`](std-3d_CN.md) 的导入。文件模块的导入列表不能为空。

`check` 能检查带有导出声明的纯库文件，验证依赖并执行初始化。调用宏时才能发现的错误需要用入口文件检查。`fmt` 只处理当前文件，不读取依赖。`optimize` 保留导入语句，压缩后的入口需要维持原有相对路径。

Python API 默认禁用文件导入。将项目内相对路径和 UTF-8 解码后的文本作为 `modules` 映射传给 `Compiler`、`compile_svg`、`compile_media`、`parse` 或 `optimize`。`filename` 默认为 `main.vela`。只提供文件名不会开放磁盘访问。读取磁盘文件时传入 [`FileModules`](std-image_CN.md#python)。

```python
from vela import compile_svg

files = {"lib/dots.vela": "vela! 0.9; export macro dot(x){ circle! $x 20 6; }"}
source = '''vela! 0.9;
import {dot} from "../lib/dots.vela";
svg! "0 0 80 40" { dot(20); dot(60); }
'''
svg = compile_svg(source, filename="art/main.vela", modules=files)
```

## 增量构建

文件输入的项目产物保留相对于工作目录的路径。例如 `vela export examples/beats.vela` 写入 `build/examples/beats.svg` 和 `build/examples/beats.wav`。工作目录外的输入会在产物名称中附加路径哈希。

| 调用 | 结果 |
| --- | --- |
| `build FILE` | 将程序保存到 `build/`。可用 `-o NAME.vprog` 指定路径，或用 `-o -` 写到标准输出。 |
| `export FILE` | 将完整 SVG 和可选 WAV 写入 `build/`，同时保存元素映射和增量数据。 |
| `export FILE --release` | 将最终产物写入 `release/`，默认使用 `-O2`，中间数据保留在 `build/`。 |
| `export FILE -o PATH` | 按扩展名选择格式。用 `-o -` 将 SVG 写到标准输出。 |
| `build -` 或 `export -` | 从标准输入读取。`build` 默认向标准输出写程序，`export` 默认写 SVG。 |

```bash
vela export examples/audio/beats.vela --stats
vela export examples/audio/beats.vela --release
vela clean
```

导出项目时，编译器按需复用计算、绘图、投影、MDCT 解码和音频块。`--stats` 将 JSON 统计写到标准错误。`--no-cache` 跳过缓存读写，仍保留[元素映射](#svg-元素反查)。显式指定输出路径且不带 `--start` 的 SVG 导出也能读取项目缓存。

缓存区分几何体和 `plane` 或 UV 贴图网格内的画面。只改贴图时可复用投影，同时保留当前源码位置。修改几何、UV 坐标或贴图 `viewBox` 会使对应投影失效。

`clean` 根据项目记录移除中间数据以及 `build/` 和 `release/` 中未经手工修改的产物。

### 修改导入的模块

修改依赖后，检查入口文件。[夜风铃](../examples/modules/main.vela)的图形和声音共用同一份乐谱。

```bash
vela check examples/modules/main.vela --manifest chimes.json
vela export examples/modules/main.vela --start 1 -o chimes.svg
```

编译器重新读取入口和所有直接、间接依赖的 VELA 文件，检查语法、导出名、循环依赖和目录边界。`from music` 与 `from "./music.vela"` 指向同一份依赖。仅修改库文件时，清单的 `source_sha256` 保持不变，`project_sha256` 随之变化。链接失败时保留上一次成功的产物和缓存。

每次检查或导出场景都会重新调用 `std:audio.read` 和 `std:image.read`。增量编译会跳过可能省略这些调用的缓存项。若返回数据相同，下游计算仍可复用。

复用以计算结果为单位。库中的函数和宏按本次源码重新绑定，编译器检查它们使用的变量和传入的参数。上游修改后若计算结果相同，下游仍可命中。具有副作用或依赖共享对象身份的初始化表达式会重新执行。只改铃身颜色时可以复用声音，修改共享音符表时画面和声音都会按新节奏更新。

`--stats` 中的 `module_const_hits` 统计复用的库常量声明，`macro_hits`、`projection_hits` 和 `pcm_hits` 分别统计复用的宏展开、三维投影和波形采样。清单里的 `audio.cache_hits` 只统计音频内核在本次运行中的复用。增量构建直接读到 PCM 时会跳过该内核，两个计数可以不同。

### 分别编译模块

以[夜风铃](../examples/modules/main.vela)为例，每次编译只读一份源码，顺序不限。链接时先列入口单元，再列它直接或间接依赖的所有库，每个库只列一次。

```bash
vela build --unit examples/modules/main.vela -o main.vprog
vela build --unit examples/modules/chimes.vela -o chimes.vprog
vela build --unit examples/modules/music.vela -o music.vprog
vela link main.vprog chimes.vprog music.vprog -o app.vprog
vela export app.vprog --start 1 -o pose.svg
```

修改乐谱后，只需重新编译 `music.vprog`，再执行链接和导出。链接器按原始文件相对项目根目录的路径解析导入。跨目录时，每次编译都指定相同的 `--module-root`。单元支持 VELA 和标准模块，须先链接才能运行。整包保留源码供定位和验证使用。链接时无需源码文件、Node 或网络。

## 音画导出

场景用 `time` 读取全局秒数。在文件顶层写 `duration! 4s;` 声明时长。每秒重复的动作可以用 `timeline(time,{duration:1,loop:true}).progress` 表示。每个声音事件在自己的 `begin` 时刻开始，波形函数读取从该事件开始算起的秒数。用 `--start` 和 `--duration` 截取音频时，独立波形只采样所需区间，有状态的回调和滤波器可能需要从事件起点预热。详见[声音事件](spec_CN.md#10-声音事件)和[音频合成](std-audio_CN.md)。

| 产物 | 命令 |
| --- | --- |
| 指定时刻的画面 | `vela export examples/pelican.vela --start 3.5 -o pelican.png` |
| 第零秒的矢量快照 | `vela export examples/pelican.vela --start 0 -o pelican.svg` |
| 完整矢量文档 | `vela export examples/beats.vela -o beats.svg` |
| 带 SVG 和声音的离线播放器 | `vela export examples/beats.vela -o beats.html` |
| 立体声 PCM16 | `vela export examples/audio/chimes.vela -o bells.wav` |
| H.264 视频，有声时包含 AAC | `vela export examples/audio/viaduct.vela --fps 30 -o train.mp4` |
| 指定前缀的整套项目产物 | `vela export examples/beats.vela --format assets -o out/beats` |

**选择格式。** 省略 `--start` 导出完整 SVG。[仪表盘](../examples/dial.vela)使用原生关键帧无限循环，[三次节拍](../examples/beats.vela)播放一次。复杂运动按声明时长自动生成近似矢量轨道。查看 `--manifest` 中的 `export.precision`（`exact`、`sampled`、`static`）和采样间隔数 `export.sampled_intervals`。HTML 使用相同导出，但要求可定位的时间轴，不支持点击或脚本。SVG 不含音轨，单独导出可能提示 `W_AUDIO_OMITTED`。若报告 `E_EXPORT_UNSUPPORTED`，可选快照或 MP4。

**选择时间段。** `--start` 指定绝对秒数，`--duration` 指定 WAV、HTML 或 MP4 片段的长度。导出片段和快照时用 `-o` 指定文件。PNG 默认取第零秒。MP4 由原生引擎逐帧渲染，使用 FFmpeg 编码。`--fps` 接受 1 至 240 的整数，默认为 30。没有有限结束时刻时请指定 `--duration`。

**选择声音。** 重复传入 `--track ID` 可选取 0 至 255 号音轨，默认混合全部音轨。`--sample-rate` 可选 48000（默认）或 44100，源码中用 `sampleRate` 读取。`--clip error` 在峰值越界时报错，明确需要硬削波时用 `--clip hard`。

## 编译三维图形

用 [`std:3d`](std-3d_CN.md) 或三维原语建模。在相机记录中使用 `orbit:45*time` 可让相机每秒绕目标转 45°。变换、光照和相机字段都描述当前姿态。`--projection-digits 3` 在输出时舍入投影坐标，深度和可见性计算保留完整精度。

### 检查三维动画

```bash
vela build examples/orbit.vela -o orbit.vprog
vela export orbit.vprog --start 1.5 -o pose.svg
vela export orbit.vprog --start 1.5 --viewport 720,540 --roi 240,150,240,240 -o detail.png
vela export orbit.vprog --start 1 --duration 2 --fps 24 -o turn.mp4
```

`--viewport 宽,高` 设置 SVG、PNG 和 MP4 的设备像素尺寸。`--roi X,Y,宽,高` 在视口内选取 PNG 或 MP4 的像素区域，源码仍能看到完整视口。反复观察同一程序，见[原生帧与共享修订](scene_CN.md)。

## 数值计算优化

数值优化默认开启，独立于 SVG 编码级别。用 `--no-numeric`（Python 参数 `numeric=False`）可对比常规执行结果。`std:audio` 处理器和 MDCT 仍可用。

[编译清单](#分步调试与来源追踪)中的 `numeric` 记录数值加速计数。

## SVG 编码

`-O0` 保留原始路径，`-O1` 和 `-O2` 压缩投影路径和绘制属性。导出单帧还是完整动画由 `export` 和 `--start` 决定。可用 `--manifest` 查看 `svg_optimization`。

## 复用静态二维图形

| 编译选项 | 效果与兼容性 |
| --- | --- |
| `-O1 --optimize-2d` 或 `-O2 --optimize-2d` | 默认目标 `portable`。用 `<defs>` 和 `<use>` 复用图形组和路径，用 `<style>` 合并重复样式。 |
| `-O2 --optimize-2d --svg-target chromium` | 额外复用多层路径。渲染器需支持 CSS `d: path(...)` 和自定义属性，否则部分路径可能不可见。 |

编译器仅在 SVG 字节数减少且 gzip（级别 9）体积不增加时采用复用方案。可在 `--manifest` 的 `svg_optimization` 中查看复用次数和节省的字节数。

含动画、脚本或已有样式表的文档会跳过结构复用。若 `fill` 或 `stroke` 使用 `context-fill` 或 `context-stroke`，整个文档也会跳过结构复用，避免新增的 `<use>` 改变取色来源。页面依赖外部 CSS 或原有 DOM 结构时，请使用 `-O0`。

## 命令行与诊断

用 `vela 命令 --help` 查看当前选项。通过 JSON Lines 共享会话见 [`vela serve`](scene_CN.md)。

```bash
vela export examples/pelican.vela --start 3.5 -o pelican.svg --manifest pelican.json
vela check examples/filter.vela --strict-refs --strict-svg
vela check --steps examples/filter.vela --snapshot-dir snapshots
vela import-svg examples/filter.svg --fidelity exact -o filter.vela
vela fmt filter.vela --compact -o compact.vela

```

输入文件可选的命令在省略文件名时从标准输入读取。`fmt`、`optimize` 和 `import-svg` 省略 `-o` 时写标准输出。标准输出一次只能用于一项结果。若已用于 SVG 或 `check --steps` 事件流，请将清单写到文件。

文件输出逐个原子替换。多文件导出中途失败时，`written` 列出已写入的文件。`check` 成功时不输出图形。默认以警告报告重复 ID 和未解析的本地引用。`--strict-refs` 将它们视为错误。检查范围见[ID 与本地引用](spec_CN.md#32-id-与本地引用)。

`--strict-svg` 检查路径、有限坐标、点对、长度、逐字位置、viewBox、变换和滤镜矩阵，也覆盖投影后的几何。它不能验证任意 CSS 或脚本。检查局部引用请加 `--strict-refs`。

诊断含错误码、文件、行列、片段和可用的调用链及输出节点。`--json-errors` 以 JSON Lines 写入标准错误。位置按 Unicode 码点计算，行列从 1 开始，源码偏移从 0 开始。

源码行超过 240 个码点时，`snippet_column` 给出截取片段的起始列，错误在片段内的下标为 `column - snippet_column`。调用链或导入链超过 12 帧时保留首尾各 6 帧，`calls_omitted` 或 `imports_omitted` 给出省略前的帧数（`after`）及省略的帧数（`count`）。过长的名称和消息可能被缩写，`bindings_omitted` 统计因名称过长而省略的绑定数。

| 错误码 | 检查项 |
| --- | --- |
| `E_VERSION`、`E_PARSE`、`E_UNSUPPORTED` | 版本声明格式、文法、未支持的构造 |
| `E_IMPORT`、`E_EXPORT`、`E_MODULE` | 导入语法、缺失或无效的导出、库的初始化与输出限制 |
| `E_IMPORT_PATH`、`E_IMPORT_DISABLED`、`E_IMPORT_NOT_FOUND` | 路径不合法、没有模块访问权限、文件缺失或不可读 |
| `E_IMPORT_CYCLE` | 依赖图中出现循环 |
| `E_IMAGE_DISABLED`、`E_IMAGE_PATH`、`E_IMAGE_FORMAT` | 禁止读图、路径无效或文件不可读、图片格式不支持或结构错误 |
| `E_NAME`、`E_UNINITIALIZED`、`E_TYPE` | 绑定、初始化、数据类型 |
| `E_CONTROL_FLOW`、`E_MACRO_CONTEXT` | 跳转范围、宏的调用位置和返回值 |
| `E_SVG_VALUE`、`E_DUP_ATTR` | SVG 值无效、位置参数冲突或 XML 属性名冲突 |
| `E_SVG_PATH`、`E_SVG_ANIMATION` | 路径数据、动画值及插值约束 |
| `E_PROGRAM` | 程序损坏或版本不匹配。用当前编译器重新构建源码。 |
| `E_DURATION`、`E_TIMELINE` | 作品时长或局部时间参数无效 |
| `E_SOUND_SYNTAX`、`E_AUDIO_CONTEXT` | 声音参数或声明位置 |
| `E_AUDIO_TIME` | 声音时长、起点无效或采样区间为空 |
| `E_AUDIO_SAMPLE`、`E_AUDIO_CLIP` | 波形函数、采样值、声道形式或混音峰值 |
| `E_EXPORT_TIME`、`E_EXPORT_UNSUPPORTED`、`E_EXPORT_IO` | 时间范围无效、输出格式无法表达内容或写入失败 |
| `E_LOCATE` | 来源映射缺失或过期、ID 不唯一或元素位置无效 |
| `E_NAMESPACE`、`E_XML`、`E_REFERENCE` | 前缀、XML 合法性、静态引用 |
| `E_3D` | 空间块位置、镜头参数、索引、面几何、变换及投影错误 |
| `E_BACKEND` | 渲染或编码内部错误 |
| `E_BUDGET` | 预算耗尽或取消 |

运行错误的 `bindings` 最多列出 12 个可见数值绑定，包括循环索引和几何参数等。路径的 `subpath` 和 `segment` 从 1 开始，移动命令也计入。`coordinate` 指明分量，`value_offset` 是该值在路径字符串内的字符偏移。

声音诊断中的 `track`、`event_index`、`sample_index`、`global_frame` 和 `channel` 分别表示声轨、事件序号、片段内采样序号、全局音频帧和声道，从 0 开始。`sample_time` 是片段内的秒数。

`mdct()` 解码错误可包含组号 `mdct_group`、组内帧号 `mdct_frame`、波形内的绝对频谱帧号 `mdct_absolute_frame` 和频点下标 `mdct_bin`，均从 0 开始。绝对频谱帧号等于组起点加组内帧号，与 `sound!` 的播放起点无关。

## SVG 元素反查

```bash
vela export examples/filter.vela
vela locate build/examples/filter.svg --id shadow
vela locate build/examples/filter.svg --id shadow --path 2 1
vela locate build/examples/filter.svg --index 3

vela export examples/filter.vela -o filter.svg --manifest filter.json
vela locate filter.svg --id shadow
```

在项目根目录运行 `locate`。对于项目构建在 `build/` 或 `release/` 下生成的 SVG，命令会自动找到元素映射。单独导出 SVG 时请同时保存清单。`locate` 会在同目录查找同名 JSON 文件，如 `filter.json`。显式指定的 `--manifest FILE` 优先于这两种方式。

`locate` 读取编译得到的 SVG 和源码文件，校验 SHA-256 摘要，返回一个 JSON 对象，包含 `index`、`name`、可选的 `id`、`file`、`line`、`column`、`offset` 和宏调用链 `calls`。无需重新编译或启动浏览器，也不执行脚本。

从 `.vprog` 导出 SVG 后，请保留原程序文件。`locate` 会校验程序和内嵌源码的摘要，结果带有 `program` 字段，文件名为程序内的模块相对路径。例如可用 `--id upper.lamp` 定位[接力灯](../examples/verification/relay.vela)上方的圆。

- 默认从根元素开始。可用 `--id` 指定唯一的 `id` 或 `xml:id`（不带 `#`），或用 `--index N` 指定元素前序编号，根为 0。
- 追加 `--path 2 1` 选择 `children[2].children[1]`，仅计算元素节点。上例选中第二个 `feMergeNode`。
- 选中动画元素时，`animation` 摘要显示目标属性、变换类型、时钟和可确定的关键帧数。较长的 `keyTimes` 只显示数量。通过 `fields` 追溯关键值表达式。
- 查询以编译时的树为准。脚本修改 DOM 后，编号或路径可能失效。运行时新增节点和整文 `raw-svg!` 没有元素级来源映射。

已知播放时刻和像素坐标时，也可以用 [`inspect_frames`](#检查编译产物) 反查候选图元的源码位置。

当元素能关联到源码图元时，`locate` 会返回以下信息。元素和实例编号仅对本次构建有效。

| 字段 | 含义 |
| --- | --- |
| `instance` | 源码图元的一次展开。多个投影片段可以共用此编号。 |
| `instances`、`callsite_instances` | 同一源码位置的展开实例数，以及其中最内层宏调用点相同的实例数。在 2D 模板合并前统计，同一次展开产生的多个投影片段只计一次。 |
| `calls[].args` | 进入宏时的参数绑定。 |
| `loops[]` | 循环位置、从 0 开始的迭代序号 `index`、本轮开始时的 `bindings` 及包围该循环的宏调用层数 `depth`。 |
| `fields` | 各最终生效字段在图元所在源码文件内的位置。`kind` 区分位置参数 `positional`、具名字段 `named` 和展开项 `spread`。值表达式与字段位置不同时，`value_offset` 给出其偏移。`binding` 给出直接引用的变量名，`path` 给出静态属性访问路径，`overrides` 统计被覆盖的同名字段数。 |

`$items[0].color` 的 `path` 为 `items[0].color`。`...theme.panel` 展开的各字段指向 `theme.panel`。路径描述此处如何取值，只追溯到当前变量。属性名须符合标识符规则，数字下标须为非负安全整数字面量。动态下标、函数调用、可选链和超过 96 个字符的路径省略 `path`。

[双峰索道](../examples/summit.vela) 中，`glazing` 的同一条 `rect` 语句绘制了两辆车上的八块玻璃。反查其中一块会得到 `instances=8` 和 `callsite_instances=2`。查看 `gondola` 的 `number` 参数即可区分两辆车。

开启 2D 复用后，`defs` 中的共享模板只保留代表实例的来源。查询实际的 `use` 元素可获得对应的宏参数和循环信息。

每层宏或循环检查前 16 个绑定，仅记录 `null`、布尔值、有限数和不超过 96 个字符的可打印字符串。名称超过 80 个字符的绑定会被略过。

## 随机生成与复现

`Math.random()` 使用当前种子。将以下程序保存为 `stars.vela`。每颗星的位置和亮度都由随机序列决定。

```vela
vela! 0.9;
svg! "0 0 320 180" {
  rect! 0 0 320 180 fill=#112640;
  for (let i=0;i<60;i++) {
    const x=Math.random()*320,y=Math.random()*180;
    circle! $x $y 1 fill=white opacity=$(.2+.8*Math.random());
  }
}
```

```bash
vela export stars.vela -o stars.svg --manifest stars.json
vela export stars.vela --seed 42 -o stars-42.svg
vela check --steps stars.vela --seed 42 --snapshot-dir snapshots
```

第一条命令在首次取样时选择新种子，在 `stars.json` 的 `seed` 字段中记录实际值。若编译在取样后失败，错误诊断会给出种子，`--json-errors` 输出也包含 `seed`。将此值传给 `--seed` 可重现这次编译。后两条命令共用种子 42，便于对照输出和快照。使用相同源码、编译器版本、执行环境及选项复现作品。

`run`、`check`、`export` 和 `optimize` 接受 `--seed`，范围为 0 至 9007199254740991 的整数。`optimize` 用同一种子核对原文与紧凑版，保留源码中的随机调用。单独编译优化结果时仍需传入相同的种子。Python 接口 `Compiler`、`compile_media`、`compile_svg`、`parse`、`optimize` 接受同名关键字，例如 `compile_svg(source, seed=42)`。

要让源码自行指定随机序列，可在取样前写 `seed! 42;`。这条指令从执行处开始生效，即使传入其他 `--seed` 也会从 42 重新取样。无参数的 `seed!;` 回到初始种子。详见[随机序列](spec_CN.md#54-随机序列)和[湖面倒影示例](../examples/reflection.vela)。

## 分步调试与来源追踪

`check --steps` 向标准输出写入事件，每行一个 JSON 对象。添加 `--snapshot-dir snapshots` 可将对应的 SVG 快照保存到 `snapshots/`。这个选项必须与 `--steps` 一起使用。前向引用在相应定义出现前会保留在 `pending` 中。

`syntax` 表示语法检查完成，`computed` 表示一条计算语句完成，`node` 表示节点或批次提交，`sound` 表示一个声音事件采样完成，`reference_pending` 表示出现待解析引用，`document` 表示文档完成。每次事件附当前 `pending` 列表、活动种子 `active_seed` 和该序列已取样的次数 `random_position`。已开始的父元素在调试快照中临时闭合。每次宏调用和直接视觉循环的一次迭代分别作为整体提交。快照不包含失败批次的一部分。空间块内收集几何时立即检查参数。投影完成后，`d3.scene!` 作为一批节点提交。清单把每个生成节点映射到源图元及宏调用链。

多文件编译中，`syntax` 在完成链接后发出。每个库文件初始化后发出一次 `module` 事件，内置标准库不产生此事件。节点来源、声音事件与调用栈使用各自文件内的 `file`、`line`、`column` 和 `offset`。诊断中的 `imports` 从入口起列出首次加载该文件的导入链。

用 `--manifest 文件名` 保存 JSON 清单，标准输出空闲时可用 `--manifest -`。`build` 报告输入源和保存的程序。`--param`、`--seed`、`--state` 和 `--camera` 在 `check` 或 `export` 时传入。原生帧导出报告输入源及其摘要、`export` 和 `stats`。以下字段按需出现在 `check` 和完整媒体导出的清单中。

| 字段 | 含义 |
| --- | --- |
| `source_sha256`、`output_sha256`、`output_bytes` | 源码和 SVG 的摘要、SVG 字节数 |
| `sources`、`project_sha256` | 按首次读取顺序列出 VELA 文件。项目摘要还包含已读取的图片。`source_sha256` 只覆盖入口 |
| `audio_files` | `std:audio.read` 读取的项目 WAV 文件，包含摘要、大小、采样率、声道数和帧数 |
| `images` | 按需记录 `std:image` 读取的图片及其摘要、大小、格式和尺寸 |
| `audio` | 采样率、声道数、使用的声轨 `tracks`、选中的声轨 `selected_tracks`（`null` 为全部）、事件来源与时序、混音峰值、PCM 字节数和摘要。`optimized_events` 与 `cache_hits` 记录优化和复用次数。仅编译画面时，`skipped_events` 记录跳过的事件数，`sample_calls` 为实际采样数，未采样事件的声道数和未混音的峰值为 `null` |
| `wave_reuse` | 分析原生波形复用时出现。`events` 为分析的事件数，`complete_hits` 为完整事件命中数（也计入 `audio.cache_hits`），`subgraph_hits` 为中间信号命中数。`reused_frames` 按命中累加帧数，可能重叠。`peak_buffer_bytes` 只统计中间采样缓冲区峰值，每次编译上限为 2 MiB |
| `strict_svg` | 是否启用全局 SVG 语义检查 |
| `timing`、`export` | `export` 命令记录画面时长类别、选段、实际时长、输出文件摘要与裁剪或补静音信息 |
| `budget_used` | 累计步数、估算分配字节数、节点计数、最终 SVG 字节数和声音事件、采样、混音帧数 |
| `syntax`、`backend`、`serialization` | 入口文件声明的版本号、编译器标识和序列化方式 |
| `vm` | 执行引擎及版本 |
| `backend3d` | 三维渲染器和投影统计 |
| `projection_digits` | 三维投影坐标输出的小数位数上限 |
| `limits`、`steps`、`step_version` | 本次限制、执行步数和计数规则版本 |
| `seed`、`random_algorithm`、`random_calls` | 初始种子、算法版本（`splitmix64-v1`）和累计取样次数。未指定种子且没有取样时 `seed` 为 `null` |
| `active_seed`、`random_position` | 结束时的种子及自上次重置以来的取样次数 |
| `origins` | 按前序排列的节点名、源码偏移和调用链 |
| `inspection` | `elements` 将元素编号映射到 `instances` 中的实例编号，无对应实例时为 `null`。实例的 `header` 指向 `headers` 中共享的字段来源表。`frame` 指向 `frames` 中从 1 开始编号的 `[父帧编号, 绑定信息]`，0 表示链结束。 |
| `incremental` | 启用增量缓存时的复用统计 |
| `pending`、`duplicates` | 未解析引用与重复 ID |
| `opaque`、`runtime_checked` | 是否整文直出、是否验证了浏览器运行效果。编译清单中的后者始终为 `false`。 |

打开来源不明的 SVG 前应检查脚本及外部引用。

## 执行预算

执行和验证默认只统计步数，不设步数上限。运行不受信任的程序时可指定 `--max-steps` 和 `--max-verification-steps`。未指定执行步数上限时，清单中的 `limits.steps` 为 `null`。

以下限制适用于 `check`、`build` 和 `export`。超出预算时报 `E_BUDGET`。`build` 和 `export` 检查输出的总字节数，包括文件和标准输出。

`--max-steps` 和 `--max-verification-steps` 的后缀 `M` 表示百万步，`--max-allocation` 的后缀 `M` 表示 MiB（1,048,576 字节）。裸整数、Python `Limits` 和 JSON 仍按步和字节计。

| 参数 | 默认上限 |
| --- | ---: |
| `--max-steps` | 不限 |
| `--max-modules` | 256 个依赖项，入口不计入 |
| `--max-module-depth` | 入口到依赖的最长路径为 64 次导入 |
| `--max-source-bytes` | VELA 源码合计 33,554,432 字节。相同文件只计一次 |
| `--max-depth` | 256 次调用，JSON 容器嵌套也以此为上限 |
| `--max-array` | 单个数组、对象、Map、Set、路径弧长索引或展开后的调用实参列表 1,000,000 项 |
| `--max-string` | 单个字符串 8,000,000 个 UTF-16 码元 |
| `--max-nodes` | 100,000 个节点 |
| `--max-output` | SVG 33,554,432 字节 |
| `--max-allocation` | `4096M`（累计分配估算 4 GiB） |
| `--max-audio-events` | 100,000 个声音事件 |
| `--max-audio-samples` | 全部事件累计 28,800,000 次波形采样 |
| `--max-audio-frames` | 14,400,000 帧，含静音区间 |
| `--max-export-bytes` | 每次构建或导出合计 134,217,728 字节，包括显式请求的清单，不含自动保存的元素映射。该限制也适用于单张图片 |

超过可配置的上限时，错误的 `budget` 给出指标、触发错误时的计数、上限和对应命令行选项。例如，`{"metric":"nodes","used":101,"limit":100,"option":"--max-nodes"}` 表示第 101 个节点触发限制。计数包括本次未获准的操作，批量操作可一次超过上限多项。优化前的中间输出也受预算限制。取消、宿主栈或系统内存限制不对应某个可调计数器。

清单中的 `step_version` 为 2。语句、表达式、调用、参数绑定、循环、解构、集合遍历、数组展开、排序和批量处理都计入统计。迭代器、回调、宏、三维顶点、面、遮挡候选、切分片段、动画采样和输出与主程序共用计数器。分配预算按累计分配量估算，进程内存峰值需单独测量。超越函数结果可能随平台数学库略有变化。命令行可用 Ctrl+C 中断。

[湖心晚照的有声版](../examples/audio/west-lake.vela) 含 128 个声音事件。运行 `vela check examples/audio/west-lake.vela --max-allocation 30000M` 为数百万次波形采样设置足够的累计分配预算。

## XML 导入与格式化

从编译后的 SVG 导入只能恢复画面，重新调节三维相机或编辑音轨需要保留原始 `.vela`。

`import-svg` 保留元素及属性 QName、命名空间声明、属性字符串、所有子节点顺序、混合文本、显式空白、注释、CDATA 和 PI。导入器实际编译并重新解析输出，核对结构。比较忽略属性排列、引号选择、实体写法和空元素写法。XML 声明不作为 PI，XML 换行按解析规则标准化。读取源字节或属性顺序的脚本可能观察到序列化差异。

对于只含普通文本的元素，`import-svg` 自动选择与正文无冲突的最短[原文块](spec_CN.md#23-文本转义与特殊节点)分隔符。`fmt` 会原样保留整个块，包括其中的注释和缩进。

结构化导入拒绝 DTD。可用[整文形式](spec_CN.md#1-执行模型)保留原文。此模式标记为 `opaque`，跳过结构和引用检查。格式化器按解析器记录的词法单元排版，移除 VELA 源码注释，保留字符串与显式 XML 注释。

## 精确优化

```bash
python -m pip install '.[optimize]'
python -m vela.tools.token_count
vela optimize examples/filter.vela --encoding o200k_base -o small.vela
vela export small.vela -o small.svg

```

`python -m vela.tools.token_count` 下载并校验分词数据，默认放在当前目录的 `.cache/vela-tokenizers` 下。可通过 `VELA_TOKENIZERS` 指定其他目录。之后可离线计数。`optimize` 生成紧凑源码并用相同的随机种子核对编译结果。含声音的程序同时核对 SVG 和音轨。若需比较 Token 数，请用同一分词器分别统计完整的原文和输出。

## Python 接口

从 `vela` 导入以下接口。`compile_media` 返回 `CompiledMedia`，各导出函数复用同一次求值，返回含文件路径、字节数、摘要与时长的 `ExportReport`。

| 调用 | 含义 |
| --- | --- |
| `rev = Compiler(source).compile(target="program")` | [复用编译后的版本](scene_CN.md)。`rev.evaluate("png", at=.75, viewport=(640,360), state={"speed":3}, camera={"eye":[4,0,10]})` 返回 PNG 字节和查询信息。 |
| `compile_svg(source)` | 返回 SVG 字节，自动跳过可省略的音频计算。`Compiler(source).compile(svg_only=True)` 可同时保留编译清单。传入 `on_step` 时完整执行 |
| `media = compile_media(source, audio=AudioOptions())` | 音频默认值为 `sample_rate=48000, channels=2, clip="error", tracks=()`。`AudioOptions(tracks=(1, 2))` 只混合 1、2 轨 |
| `export_assets(media, path)` | 使用 `path` 作为文件名前缀 |
| `export_wav(media, path, start=0, duration=None)` | 写入 WAV，可选取片段 |
| `export_html(media, path, start=0, duration=None)` | 写入离线 HTML，可选取片段 |

`media.svg` 是 SVG 字节，`media.audio` 是 `None` 或 `AudioBuffer(sample_rate, channels, frames, pcm)`。`pcm` 为只读、左右声道交错的小端 float32 字节，`media.manifest` 为编译清单。观察任意时间表达式时，用 `target="program"` 编译，再按指定时刻取帧。

下面的 `optimize` 调用需要先按上一节安装可选依赖并准备词表。

```python
from pathlib import Path
from vela import Compiler, Limits, VelaError, compile_svg, format_source, import_svg, optimize

source = import_svg(Path("examples/filter.svg").read_bytes())
compact = format_source(source, compact=True)
svg_bytes = compile_svg(compact, strict_refs=True, strict_svg=True)
short = optimize(compact, encoding="o200k_base")

vm = Compiler(short, limits=Limits(steps=100_000), cancel=lambda: False)
try:
    output = vm.compile()
    manifest = vm.manifest(output)
except VelaError as error:
    print(error.diagnostic(short, "short.vela"))
```

每次构造一个 `Compiler` 实例。`on_step(event, document)` 在步骤处同步调用，传入当前文档。需要历史快照时请在回调内调用 `serialize(document)` 保存字节。`cancel` 返回真时终止。`Parser(source).parse()` 返回源语法树，`parse(source)` 返回执行后的 XML 树。

### 观察宏调用和循环迭代

用 `observe` 查看宏的输出，将宏参数与生成的几何和声音事件进行比较。

```python
from vela import Compiler

source = """vela! 0.9;
import {sample} from "std:audio";
macro cue(x,at) {
  circle! $x 20 6;
  sound! $(sample(Array.from({length:2400},(_,i)=>.2*Math.sin(2*Math.PI*440*i/48000)),48000)) begin=$at;
}
svg! "0 0 40 40" { cue(20,1); }"""

rows = []
Compiler(source, observe={"cue": rows.append}).compile()
row, = rows
circle, = row.nodes
sound, = row.sounds
assert float(circle.attributes["cx"]) == row.args["x"]
assert sound.start_frame == row.args["at"] * sound.sample_rate
```

传入 `observe=callback` 可观察所有宏调用和视觉上下文中的循环迭代。传入映射时，用宏定义名选择宏，用 `None` 键选择循环。可用 `("lib.vela", "cue")` 指定定义文件，优先于单独的宏名，导入别名不影响选择。函数内部的循环不触发回调。每次选中的展开成功提交时，回调收到一个只读的 `vela.Expansion`，先子后父。后续错误仍可能导致编译失败，请在 `compile()` 成功后再检查收集到的结果。

- `name` 是宏名，`index` 是从 0 开始的循环序号，不适用的字段为 `None`。`id` 仅在本次编译中有效。`args` 映射记录宏参数或循环变量的初始绑定，沿用 [`locate` 的标量记录限制](#svg-元素反查)。`source` 映射用 `file`、`line`、`column` 和 `offset` 标出宏调用处或循环的位置。`definition` 标出宏的定义位置，循环时为 `None`。`parent` 提供上层展开的上下文（如有）。
- `nodes` 是整份 SVG 优化前输出的节点元组，可查看节点名 `name`、属性映射 `attributes`、子节点元组 `children`、文本 `value`、处理指令的目标名 `target` 和来源 `source`。收集三维几何时 `nodes` 为 `None`，在 `plane` 的二维内容中展开时仍为元组。
- `sounds` 是声音排期元组，包含 `source`、`track`、`index`、`start_frame`、`frames`、`sample_rate` 和 `sampled`，不含 PCM 数据。`sampled=False` 表示跳过了采样，无法据此判定静音。父级结果包含后代产出，统计时请避免重复计数。

启用观察后，`svg_only` 的采样规则、随机数序列和执行预算保持不变。编译清单不增加字段，也不会开启 `--steps`。增量编译会跳过可能使回调遗漏展开的片段复用。

### 检查编译产物

可直接用浏览器打开构建的 SVG，或用 [`export`](#音画导出) 导出音画同步的 HTML。脚本可以按需选择检查方式。

- 比较 SVG 结构时，给 `vela.tools.svg_diff.compare_svg` 传入两个 `xml.etree.ElementTree` 根元素。匿名节点的匹配仅供参考。
- 比较音频时，给 `vela.tools.pcm_diff.compare_audio` 传入两个 WAV 文件的 `pathlib.Path`。它会核对格式和整段整数 PCM。

以上比较无需浏览器。若需要从画面反查源码，可在仓库根目录运行 `python -m pip install ".[render]"`。没有系统 Chromium 时再运行 `python -m playwright install chromium`。

```python
from pathlib import Path
from vela import Compiler
from vela.preview import inspect_frames

vm = Compiler(Path("examples/beats.vela").read_text(encoding="utf-8"))
svg = vm.compile(svg_only=True)
png, trace = inspect_frames(vm, svg, [0.5], region=(75, 50, 1, 1))
for node in trace["nodes"]:
    if node["affected_pixels"]:
        print(node["name"], node["line"], node["calls"])
```

`inspect_frames` 使用同一编译器实例生成的 SVG 字节，返回完整画面的 PNG。`region` 以左上角为原点，单位为像素，格式为 `(x, y, 宽, 高)`。第 0.5 秒时，蓝色圆覆盖了 `(75, 50)` 处的标记。隐藏这个圆会改变该像素，因此它的 `affected_pixels` 为 1。

用 `rev.evaluate("png", at=.5, viewport=(640,360))` 可在任意时刻获取原生图像。上面的可选浏览器探针面向已导出的 SVG。

## 测试与复现

在仓库根目录运行 Rust 测试。运行 Python 测试前请先[安装 Python 包](#安装与首次构建)。

```bash
cargo test --locked -p vela-stdlib -p vela-core -p vela-cli
python -m unittest                                      # 快速测试
python -m unittest tests.test_audio                      # 指定模块
python -m unittest discover -k mdct                      # 从全部测试中筛选
VELA_TEST_SUITE=full python -m unittest discover -v      # 完整回归
```

如需分词和浏览器检查，在完整回归前准备可选依赖。词表和渲染记录保存在本机的 `.cache/` 目录中。

```bash
python -m pip install '.[optimize,render]'
python -m vela.tools.token_count
python -m tests.render
```

上述环境变量写法适用于 Bash。PowerShell 可先设置 `$env:VELA_TEST_SUITE="full"`，运行测试后用 `Remove-Item Env:VELA_TEST_SUITE` 恢复快速测试。Node.js 用于计算结果对照，包含 `groupBy` 的测试需要 Node.js 22 或更高版本。浏览器测试优先使用系统 Chromium，也可预先运行 `python -m playwright install chromium`。缺少 Node.js 或词表时，相关单元测试标为跳过。渲染测试仅加载已审查的项目样例并拦截外部请求。

### 自定义评测

以下是开发者工具，请准备好[分词数据](#精确优化)后在仓库根目录运行。

`python -m tests.bench repr` 读取本地 JSONL 清单，每行描述一个样例。文件路径相对于清单所在目录。比较手写程序时提供 `program`，测量从 SVG 导入的结果时省略它。以下示例将清单和结果放在仓库根目录的 `.cache/` 中。

```bash
echo '{"case_id":"filter","program":"../examples/filter.vela","svg":"../examples/filter.svg"}' > .cache/cases.jsonl
python -m tests.bench repr --manifest .cache/cases.jsonl --out .cache/repr.jsonl
```

若需记录逐帧验证结果，运行 `python -m tests.render` 时设置环境变量 `VELA_RENDER_EVIDENCE=.cache/render.json`，再给 `python -m tests.bench repr` 添加 `--render-evidence .cache/render.json`。湖心晚照、双峰索道和月下鹤灯的参考 SVG 使用两位投影精度，在清单中增加 `"projection_digits": 2`。双峰索道和月下鹤灯还需设置 `"optimization": 1` 对应 `-O1`。

`python -m tests.bench generate` 接受本地模型配置和任务清单。任务每行包含 `case_id`、`prompt` 和可选的 `images` 路径数组。配置中的 `rules`、`example`、`spec` 是相对于配置文件的路径，分别指向[模型生成指南](model-guide.md)、自选示例和[完整语言规范](spec_CN.md)。下方配置使用英文版语言规范。

```json
{
  "encoding": "o200k_base",
  "conditions": ["SVG", "G0", "G1", "G2", "G3"],
  "rules": "../docs/model-guide.md",
  "example": "../examples/dial.vela",
  "spec": "../docs/spec.md",
  "model": "your-model",
  "settings": {"temperature": 0},
  "max_repairs": 1,
  "endpoint": "https://example.org/v1/chat/completions",
  "api_key_env": "VELA_API_KEY"
}
```

将上述配置保存为 `.cache/config.json`，即可离线检查请求。

```bash
echo '{"case_id":"clock","prompt":"画一个有 60 根刻度的钟面。"}' > .cache/tasks.jsonl
python -m tests.bench generate --config .cache/config.json --tasks .cache/tasks.jsonl --out .cache/dry-run.jsonl
```

SVG 与 G0 不含指南，G1 使用模型生成指南，G2 追加示例，G3 只读取完整语言规范。实际发送请求前，需设置模型名、服务地址及配置指定的环境变量，并显式添加 `--live`。两条评测命令编译 VELA 时都使用初始种子 42，模型采样参数单独配置。
