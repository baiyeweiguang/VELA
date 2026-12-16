# VELA 编译器使用说明

[English](usage.md) · **简体中文**

## 安装与首次构建

主包需要 Python 3.10 或更高版本。程序导入 `std:3d` 时，另需[安装 C++ 扩展](std-3d_CN.md#安装与检查)。以下命令从项目根目录运行。运行 `python -m pip install .` 后也可将 `python -m vela` 替换为 `vela`。

将下面的程序保存为 `dots.vela`。有关语法和 SVG 映射，参见[语言规范](spec_CN.md)。

```vela
!vela 0.5;
const points=[[10,20],[30,20],[50,20]];
svg "0 0 60 40" {
  for (const [i,[x,y]] of points.entries()) {
    circle $x $y $(4+i) fill=#197b92;
  }
}
```

```bash
python -m vela check dots.vela --strict-refs
python -m vela build dots.vela
```

`check` 检查程序，`build` 生成 `build/dots.svg`。在浏览器中打开它，可以看到三个从左到右逐渐变大的圆。通过 [`render` 和 `diff`](#渲染差异检测与源码反查) 可以取帧或比较画面。

`!vela 0.5;` 声明文件版本。编译器按当前语言规则处理所有输入，不保证兼容旧程序。复现历史作品时，请使用当时的编译器。

## 编译多文件项目

用入口文件编译完整作品。示例[夜风铃](../examples/modules/main.vela)用 `import { chime } from chimes;` 导入[绘图宏](../examples/modules/chimes.vela)，用 `import { play as melody } from music;` 导入[配乐](../examples/modules/music.vela)。两者共享同一张音符表。

`from music` 等价于 `from "./music.vela"`，只查找当前源文件同目录下的 `music.vela`。跨目录或文件名含连字符时写完整相对路径，如 `from "../audio/wind-bell.vela"`。详见[模块](spec_CN.md#11-模块)。

```bash
python -m vela check examples/modules/music.vela
python -m vela check examples/modules/main.vela --strict-refs --strict-svg
python -m vela export examples/modules/main.vela -O1 -o chimes.html --manifest chimes.json
```

文件输入默认以入口所在目录为模块根。项目跨目录时，使用 `--module-root .` 允许访问当前目录内的文件。编译器会检查实际路径，拒绝越界的符号链接、绝对导入路径、网络地址与输出文件冲突。标准输入默认关闭文件导入，显式指定 `--module-root` 时从该目录解析入口的相对路径。`--no-imports` 可用于单文件测评。

通过标准输入编译、启用 `--no-imports` 或在 Python 调用中省略 `modules` 时，仍可导入标准模块。标准模块不占用文件数、文件导入深度和依赖源码字节预算，函数执行仍计入计算和分配预算。

链接时会检查入口及所有依赖中的标准库导入。[音频标准库](std-audio_CN.md) `std:audio` 可以用纯 Python 运行。[三维建模标准库](std-3d_CN.md) `std:3d` 需要 C++ 扩展，即使未调用三维建模函数或仅写 `import {} from "std:3d";`，缺少扩展也会在导入处报 `E_BACKEND`。文件模块的导入列表不能为空。

`check` 能检查带有导出声明的纯库文件，验证依赖并执行初始化。调用宏时才能发现的错误需要用入口文件检查。`fmt` 只处理当前文件，不读取依赖。`optimize` 保留导入语句，压缩后的入口需要维持原有相对路径。

Python API 默认禁用文件导入。将项目内相对路径和 UTF-8 解码后的文本作为 `modules` 映射传给 `Compiler`、`compile_svg`、`compile_media`、`parse` 或 `optimize`。`filename` 默认为 `main.vela`。只提供文件名不会开放磁盘访问。

```python
from vela import compile_svg

files = {"lib/dots.vela": "!vela 0.5; export macro dot(x){ circle $x 20 6; }"}
source = '''!vela 0.5;
import {dot} from "../lib/dots.vela";
svg "0 0 80 40" { dot(20); dot(60); }
'''
svg = compile_svg(source, filename="art/main.vela", modules=files)
```

## 增量构建

`build` 根据调用方式决定输出。

| 调用方式 | 结果 |
| --- | --- |
| `build FILE` | 在 `build/` 下构建项目，生成 SVG，有声音时同时生成 WAV。 |
| `build FILE -o PATH` | 只写一份 SVG，文件后缀不影响格式。用 `-o -` 写到标准输出。 |
| `build` 或 `build -` | 从标准输入读取，默认将 SVG 写到标准输出，也可用 `-o PATH` 保存到文件。 |

显式指定 SVG 输出或从标准输入读取时，不创建项目构建目录。其他格式用 [`export`](#音画导出) 导出。

```bash
python -m vela build examples/audio/beats.vela -O1 --stats
python -m vela build examples/audio/beats.vela --release
python -m vela build examples/audio/beats.vela -O1 --no-cache
python -m vela clean
```

项目构建以当前目录为工程根，保留入口的相对路径。上例生成 `build/examples/audio/beats.svg` 和 `build/examples/audio/beats.wav`，中间数据保存在 `build/examples/audio/beats/`。工程外的入口附加路径摘要以区分同名文件。

| 选项 | 行为 |
| --- | --- |
| `--release` | 要求输入文件，与 `-o` 互斥。成品写入 `release/`，中间数据仍留在 `build/`。默认使用 `-O2 --optimize-2d`，显式 `-O` 可覆盖优化等级。 |
| `--no-cache` | 跳过增量数据的读取和更新，也可用于 `build FILE -o PATH` 以禁用缓存读取。 |
| `--stats` | 向标准错误输出 JSON，列出各类命中次数、保存次数和对象读写字节数。 |

项目构建还会在入口的中间数据目录中保存[元素映射](#svg-元素反查)，即使使用 `--no-cache` 也会写入。常规构建写入 `build.map.json`，发布构建写入 `release.map.json`。

每次构建都解析源码，按输入复用函数、宏、循环、图形片段、三维投影、MDCT 解码和音频块。无法安全重放的状态会重新计算。依赖随机数的计算可用 `!seed` 或 `--seed` 固定序列。首次构建或大范围修改可能增加耗时。

只改 `plane` 或带 UV 贴图的 `mesh` 内部的 SVG 图形时，编译器可以复用投影，重新挂载本次的图形及其源码位置。改变几何、UV 坐标或贴图的 `viewBox` 会使投影缓存失效。贴图内容仍计入执行预算并接受正常校验。

从 VELA 源文件读取入口时，`build FILE -o PATH`（含 `-o -`）、`render` 和 `diff` 会自动读取该入口已有的 `build` 缓存，复用兼容的结果。这也适用于 `build --release` 建立的缓存。这三个命令重新检查源码、依赖和选项，遇到缺失或失效的条目就重新计算，不创建或更新缓存。请在同一工程根目录运行，在清单的 `incremental` 中查看复用统计。

### 修改导入的模块

多文件项目始终对入口执行 `build`。例如先构建[夜风铃](../examples/modules/main.vela)，再修改 [chimes.vela](../examples/modules/chimes.vela) 中的铃身颜色，重复执行同一条命令。

```bash
python -m vela build examples/modules/main.vela -O1 --stats --manifest chimes.json
```

编译器重新读取入口和所有直接、间接依赖，检查语法、导出名、循环依赖和目录边界。`from music` 与 `from "./music.vela"` 指向同一份依赖。仅修改库文件时，清单的 `source_sha256` 保持不变，`project_sha256` 随之变化。链接失败时保留上一次成功的产物和缓存。

复用以计算结果为单位。库中的函数和宏按本次源码重新绑定，编译器检查它们使用的变量和传入的参数。上游修改后若计算结果相同，下游仍可命中。具有副作用或依赖共享对象身份的初始化表达式会重新执行。只改铃身颜色时可以复用声音，修改共享音符表时画面和声音都会按新节奏更新。

`--stats` 中的 `module_const_hits` 统计复用的库常量声明，`macro_hits`、`projection_hits` 和 `pcm_hits` 分别统计复用的宏展开、三维投影和波形采样。清单里的 `audio.cache_hits` 只统计音频内核在本次运行中的复用。增量构建直接读到 PCM 时会跳过该内核，两个计数可以不同。

`clean` 按 `build/` 内的记录删除中间数据和两个目录中未被手动改动的成品。`export` 始终全量编译。

## 选择计算后端

`check`、`build`、`render`、`diff` 和 `export` 默认使用 Python 参考解释器。安装 [C++20 扩展](std-3d_CN.md#安装与检查) 后，计算密集的程序可以通过 `--backend cpp` 使用 C++ 虚拟机。指定 `--backend auto` 时优先选择可用的原生扩展。显式选项优先于环境变量 `VELA_BACKEND`。

```bash
python -m pip install ./native
python -m vela build examples/pelican.vela --backend cpp -o pelican.svg --manifest pelican.json
```

`--backend` 选择执行 VELA 程序的虚拟机，`--3d-backend` 选择基础三维图元和 `camera.project` 的计算后端。复现随机程序时，请对每次编译使用相同的 `--seed`。

## 音画导出

可直接把手写波形传给 `!sound`，也可从 [`std:audio`](std-audio_CN.md) 导入振荡器、包络、滤波器和效果器。迁移使用全局 `noise` 或 `mdct` 的旧程序时，在每个用到这些函数的文件中，紧接版本声明添加 `import {noise,mdct} from "std:audio";`，按需保留名称。调用方式不变。

运行 `python -m pip install ./native` 可安装可选的 C++ 音频内核。只用标准库振荡器、包络和效果器等构建的波形可自动加速，无需指定 `--backend cpp`。默认还会将部分纯数值回调与处理链一起执行，可通过 `--no-numeric` 关闭回调加速。其他手写回调保留逐帧求值顺序。密集 MDCT 频谱的逆变换使用随扩展提供的 [PocketFFT](../native/third_party/pocketfft/README.md)，与纯 Python 变换可能有浮点舍入差异。

安装扩展后，在仓库根目录运行 `python -m tests.bench_audio` 可对比两套音频内核。默认固定 Python 虚拟机、48 kHz 和 `-O1`，每种实现预热一次后交替测量五次，报告完整 `compile_media` 耗时中位数和最大 PCM 误差。

对包含[声音事件](spec_CN.md#10-声音事件)的作品，仅构建 SVG 时（指定 `-o` 或从标准输入读取）会给出 `W_AUDIO_OMITTED` 提示。这类构建与 `render`、`diff` 都跳过与画面无关且可安全省略的声音采样，不做混音。用 `check` 检查完整音画。`export` 必须指定 `-o`，由后缀推断格式，也可显式指定 `--format assets|wav|html`。

| 命令 | 产物 |
| --- | --- |
| `python -m vela export examples/beats.vela --format assets -o build/beats` | 完整的 `build/beats.svg` 和双声道 PCM16 `build/beats.wav`。无声时只写 SVG |
| `python -m vela export examples/beats.vela -o beats.wav` | 单独的 WAV，默认到最后一段声音结束。无声作品须用 `--duration` 指定静音长度 |
| `python -m vela export examples/beats.vela -O1 -o beats.html` | 自包含的离线播放器。默认到画面和声音中较晚的结束时间，无限或未知时长需指定 `--duration` |
| `python -m vela export examples/audio/chimes.vela -O1 -o build/chimes.html` | 用 `std:audio` 合成铃声，让声音和动画共用时间标记 |
| `python -m vela export examples/audio/viaduct.vela -O1 --duration 14 -o build/viaduct.html` | 暮色山行，14 秒 |
| `python -m vela export examples/audio/west-lake.vela -O1 --duration 24 --projection-digits 2 --max-steps 2000M --max-allocation 30000M -o build/west-lake.html` | 湖心晚照，24 秒 |

- `--start` 与 `--duration` 仅用于 WAV 和 HTML，单位为秒。起点默认为 0。音频按原时间轴上的两个端点取整，超出区间的部分裁去，不足时补静音。完整资产始终从 0 开始，保留开头的静音。
- `--track ID` 只混合指定声轨（0–255），可重复指定，默认混合全部。各轨保留相同的起点和总时长。`viaduct.vela` 的 0 轨是轮轨声，1 轨是汽笛声。
- `--sample-rate` 取 `48000`（默认）或 `44100`，源码用 `sampleRate` 读取。`--clip error`（默认）在最终峰值超过 1 时报错，`--clip hard` 将波形截到 `[-1,1]`。编译器默认加速纯数值波形并复用重复采样结果。
- 播放器支持暂停、跳转、重播、静音、音量和循环。有声音时，播放器根据浏览器提供的音频输出时间戳定位 SMIL 和 CSS 动画。浏览器不支持输出时间戳时，使用音频上下文时钟。HTML 不支持脚本、超链接、交互事件、外部资源、`foreignObject` 和 `!raw-svg`，这些作品可用 `--format assets` 导出。

## 编译三维图形

纯 Python 环境可以使用[三维空间](spec_CN.md#9-三维空间)的全部基础图元，包括用顶点和面数组定义的 `mesh`，也可以调用 `camera.project`。使用[多光源、材质、阴影、轮廓或隐藏线样式](spec_CN.md#94-网格消隐和光照)时，请安装 `./native` 并使用 `--3d-backend auto` 或 `--3d-backend cpp`。这些属性无需额外导入。

下面的单文件示例使用 `std:3d` 拉伸一个带孔的轮廓，沿外框、孔边和侧棱描线。将源码保存为 `frame.vela`。

```vela
!vela 0.5;
import {extrude} from "std:3d";
const frame=extrude("M-2 -2H2V2H-2Z M-1 -1H1V1H-1Z",.6);
svg "0 0 320 240" {
  !space3d {
    !camera 4 3 7;
    !light 2 4 3;
    mesh ...frame fill=#4ab6b2 stroke=#174555;
  }
}
```

在仓库根目录安装扩展并编译示例。

```bash
python -m pip install ./native
python -m vela build frame.vela --no-imports -o frame.svg
```

`check`、`build`、`render`、`diff` 和 `export` 接受 `--3d-backend auto|python|cpp`。显式参数优先于环境变量 `VELA_3D_BACKEND`。对 `!space3d` 和 `camera.project`，默认的 `auto` 在未安装扩展时使用 Python，`cpp` 则要求原生内核。即使指定 `--3d-backend python`，`std:3d` 函数仍使用 C++。传给 `surface` 等函数的回调由 `--backend` 选定的虚拟机执行。

`!space3d` 的默认相机从 `(0,0,10)` 看向原点，主点居中，竖直视场角为 60°。修改视角时可单独写 `!camera 4 3 8;`。后续块沿用最近的相机和内参，写 `!camera; !intrinsic;` 可恢复默认配置。

以下示例中，`visibility.vela` 和 `orbit.vela` 使用 `std:3d`，其余示例可直接在纯 Python 环境中编译。

```bash
python -m vela check examples/visibility.vela --strict-refs
python -m vela build examples/visibility.vela -o visibility.svg
python -m vela build examples/orbit.vela -o orbit.svg --manifest orbit.json
python -m vela build examples/orbit.vela --projection-digits 3 -o orbit-small.svg
python -m vela build examples/west-lake.vela --projection-digits 2 -o west-lake.svg
python -m vela build examples/summit.vela --projection-digits 2 -O1 -o summit.svg
python -m vela build examples/crane-lantern.vela --projection-digits 2 -O1 -o crane-lantern.svg
```

[`visibility.vela`](../examples/visibility.vela) 用正交投影绘制甜甜圈形的环面，`mode=hidden` 只保留可见网格线。将它改成 `mode=wireframe` 可以查看全部网格线。[`orbit.svg`](../examples/orbit.svg) 在浏览器中播放预计算的相机环绕动画。复杂模型可以先用较少的面和 `samples` 检查构图，再逐步增加细节。

[月下鹤灯](../examples/crane-lantern.vela) 用 `mesh` 的 `uv` 坐标把鹤纹贴到灯笼曲面上。`clipId=silk` 让灯骨和高光只出现在可见的灯面上。打开[动画](../examples/crane-lantern.svg)，可以看到蝴蝶在第 1.2 秒飞过灯前，第 5.2 秒隐入灯后。

网格边合并、重复点和共线点清理会在消隐后自动执行。线框需要跨转角连接时，可设置 `stroke-linecap=round`。连接处的抗锯齿可能与逐边绘制略有差异。虚线保留各边的起笔位置。

三维圆和椭圆通常可以省略 `segments`。完整轮廓可直接生成 SVG 圆或椭圆，部分可见的描边和动画可生成椭圆弧。需要固定多边形外观时可写 `segments=12`。填充面相互遮挡等情况下的处理见[圆和椭圆的投影](spec_CN.md#圆和椭圆的投影)。

`check`、`build`、`render`、`diff` 和 `export` 接受 `--projection-digits N`，范围为 0 至 6，默认 6。Python 接口可用 `compile_svg(source, projection_digits=3)`。它只对输出的三维投影坐标取舍，不降低裁剪和深度计算精度，也不改写普通二维 SVG、描边宽度或作者指定的关键帧时间。消隐后的轮廓可能因舍入而发生变化，自动补充的切换时刻也可能随之改变。低精度可能让极短线段重合或消失。可从 3 位开始比较，在小范围 `viewBox`、精细线条或高倍放大时保留 6 位。

### 检查三维动画

将[标牌样例](spec_CN.md#95-时间轴与三维运动)保存为 `sign.vela`。先用较低的 `samples` 核对位置和光照。要检查某段短暂的遮挡，可在 `!timeline` 或 `!orbit` 中指定 `keyTimes`。例如 4 秒动画中的 `keyTimes=$([0,.48,.5,.52,1])` 会在第 1.92、2、2.08 秒和首尾采样。在 `!timeline` 上指定时，同一时间轴上的二维函数动画也沿用这组时刻。

诊断中的 `frame` 从 0 开始，`keyframe_time` 是该帧在周期中的归一化时间。用 `render --time` 或 `diff --time` 检查画面时传入文档中的实际秒数。

```bash
python -m vela build sign.vela --strict-svg --strict-refs -O1 -o sign.svg
python -m vela render sign.vela --time 1 -o sign.png
python -m vela diff sign.vela --time 1 3 -o change.png --report change.json
```

即使使用 `-O0`，编译器也会按图元选择插值方式并在遮挡变化附近尝试细化采样。补采样使用已求出的姿态，不会再次执行用户函数。对于两个时刻之间发生的快速转向或短暂交叉，增加 `samples` 或补写 `keyTimes` 后再核对画面。

需要在画布上限定高光范围时，可将图元的[可见区域](spec_CN.md#可见区域与-clipid)导出为裁剪路径。需要图案随表面改变透视时，平面用 `plane`，曲面用[带 UV 的网格](spec_CN.md#98-网格贴图)。减小 `tolerance` 可提高透视贴图精度，同时会增加三角形和输出节点。先检查静态映射，再增加姿态采样密度。

## 数值计算优化

数值加速默认开启，独立于 SVG 编码级别。支持定长循环、查表、标量递推、定长数组解构和三维向量运算。用 `--no-numeric`（Python 参数 `numeric=False`）可关闭数值加速，核对普通虚拟机的计算结果。此选项不影响 `std:audio` 内置处理器和 MDCT 的原生实现。

C++ 三维内核自动并行采样。`--jobs N`（Python 参数 `jobs=N`）指定线程上限，取 1–64，默认最多 4 个。`--jobs 1` 强制串行。

`--manifest` 中的 `numeric.calls` 记录省去的虚拟机调用次数，`numeric.batches` 记录命中的执行计划数，`numeric.vector_calls` 记录加速的 `dot`、`cross` 和 `normalize` 调用次数。使用 C++ 后端时，可通过 [`vm.capabilities`](std-3d_CN.md#安装与检查) 检查已安装扩展提供的加速能力。

## 压缩 SVG 动画

`check`、`build`、`render`、`diff` 和 `export` 可用 `-O` 选择 SVG 输出优化级别。Python 和 C++ 后端共用这一步。要压缩 VELA 源码的 Token 数，见[精确优化](#精确优化)。

```bash
python -m vela build examples/west-lake.vela --projection-digits 2 -O1 -o lake-compact.svg
python -m vela build examples/west-lake.vela --projection-digits 2 -O2 --visual-error 0.15 -o lake-smooth.svg --manifest lake.json
```

| 选项 | 适用场景 | 对输出的影响 |
| --- | --- | --- |
| `-O0`（默认） | 需要保留原有 SVG 结构和属性 | 关闭输出优化 |
| `-O1` | 需要保留采样坐标与切帧时刻 | 在绝对、相对、水平和垂直路径命令之间选择短写法，合并自动生成的离散轨道中的连续重复值，保留显式时间表和线性动画停顿的两端，合并重复绘制样式 |
| `-O2` | 允许在采样点之间平滑运动 | 在 `-O1` 基础上拟合等间隔连续运动的顶点和锚点。显式时间表、补采样和轮廓切换保留各自的时刻 |

默认只处理 `!space3d` 生成的图元。`--visual-error` 仅用于 `-O2`，取有限正数，默认 0.15。阈值按投影取舍后的原始采样时刻计算，单位是路径所在坐标系的用户单位。它不约束采样之间的画面、变换后的屏幕像素或抗锯齿差异。需要保留离散轨道的切换时刻时选 `-O1`。

加上 `--optimize-2d` 后，编译器也会紧凑编码手写二维折线。支持绝对 `M`、`L`、`Z` 和省略 `L` 的坐标对，最多六位小数。路径可以是静态的，也可以只带一个等间隔、结构一致的线性 `animate d` 动画。曲线、自定 `keyTimes`、叠加动画等跳过这一步。

Python 接口可写 `compile_svg(source, optimization=2, visual_error=0.15, optimize_2d=True)`。`--manifest` 的 `svg_optimization` 记录优化选项、处理的轨道数、拟合轨道数、优化前后的关键帧数、二维路径数和样式节省字节数。全局处理在 `document` 事件前完成，输出以最后一次快照为准。优化过程也计入编译预算。

## 复用静态二维图形

| 编译选项 | 效果与兼容性 |
| --- | --- |
| `-O1 --optimize-2d` 或 `-O2 --optimize-2d` | 默认目标 `portable`。用 `<defs>` 和 `<use>` 复用图形组和路径，用 `<style>` 合并重复样式。 |
| `-O2 --optimize-2d --svg-target chromium` | 额外复用多层路径。渲染器需支持 CSS `d: path(...)` 和自定义属性，否则部分路径可能不可见。 |

编译器仅在 SVG 字节数减少且 gzip（级别 9）体积不增加时采用复用方案。可在 `--manifest` 的 `svg_optimization` 中查看复用次数和节省的字节数。

含动画、脚本或已有样式表的文档会跳过结构复用。若 `fill` 或 `stroke` 使用 `context-fill` 或 `context-stroke`，整个文档也会跳过结构复用，避免新增的 `<use>` 改变取色来源。页面依赖外部 CSS 或原有 DOM 结构时，请使用 `-O0`。

## 命令行与诊断

日常工作用 `check` 检查、`build` 构建、`render` 取帧、`diff` 比较画面。`locate` 从 SVG 元素反查源码，`export` 导出媒体，`import-svg` 将 SVG 转为 VELA，`fmt` 格式化源码，`optimize` 减少 Token 数，`clean` 清理项目构建产物。

```bash
python -m vela build examples/pelican.vela -o pelican.svg --manifest pelican.json
python -m vela check examples/filter.vela --strict-refs --strict-svg
python -m vela check --steps examples/filter.vela --snapshot-dir snapshots
python -m vela import-svg examples/smil.svg --fidelity exact -o smil.vela
python -m vela fmt smil.vela --compact -o compact.vela
```

输入文件可选的命令在省略文件名时从标准输入读取。`import-svg`、`fmt`、`optimize`、`render` 和以 VELA 源码为输入的 `diff` 省略 `-o` 时写标准输出。比较两份 SVG 时，`diff` 在未指定报告文件时将 JSON 写到标准输出。标准输出一次只能用于一项结果。若已用于 SVG、PNG、报告或 `check --steps` 事件流，请将清单写到文件。

文件输出逐个原子替换。多文件导出中途失败时，`written` 列出已写入的文件。`check` 成功时不输出图形。默认以警告报告重复 ID 和未解析的本地引用。`--strict-refs` 将它们视为错误。检查范围见[ID 与本地引用](spec_CN.md#32-id-与本地引用)。

`--strict-svg` 在节点提交前检查路径命令及参数、坐标有限性、点对、常用长度、文本逐字坐标、viewBox、图形与渐变和图案变换、滤镜矩阵尺寸、SMIL 时长、关键值、时间点、样条和连续插值的路径结构。三维投影结果也接受检查。整文 `!raw-svg` 不支持该选项。静态检查不解析完整 CSS、脚本或全部 SVG 属性语义。`--strict-refs` 独立控制本地引用。普通字符串默认保持透传，使用属性数组、变换矩阵对象或采样函数时自动检查相应节点。严格模式还会提示普通 `animate` 的变换动画存在播放兼容性问题，可使用 `animateTransform` 或时间轴内的 `transform=$(fn)`。

诊断含错误码、文件、行列、片段和可用的调用链及输出节点。`--json-errors` 以 JSON Lines 写入标准错误。位置按 Unicode 码点计算，行列从 1 开始，源码偏移从 0 开始。

源码行超过 240 个码点时，`snippet_column` 给出截取片段的起始列，错误在片段内的下标为 `column - snippet_column`。调用链或导入链超过 12 帧时保留首尾各 6 帧，`calls_omitted` 或 `imports_omitted` 给出省略前的帧数（`after`）及省略的帧数（`count`）。过长的名称和消息可能被缩写，`bindings_omitted` 统计因名称过长而省略的绑定数。

| 错误码 | 检查项 |
| --- | --- |
| `E_VERSION`、`E_PARSE`、`E_UNSUPPORTED` | 版本声明格式、文法、未支持的构造 |
| `E_IMPORT`、`E_EXPORT`、`E_MODULE` | 导入语法、缺失或无效的导出、库的初始化与输出限制 |
| `E_IMPORT_PATH`、`E_IMPORT_DISABLED`、`E_IMPORT_NOT_FOUND` | 路径不合法、没有模块访问权限、文件缺失或不可读 |
| `E_IMPORT_CYCLE` | 依赖图中出现循环 |
| `E_NAME`、`E_UNINITIALIZED`、`E_TYPE` | 绑定、初始化、数据类型 |
| `E_CONTROL_FLOW`、`E_MACRO_CONTEXT` | 跳转范围、宏的调用位置和返回值 |
| `E_SVG_VALUE`、`E_DUP_ATTR` | SVG 值无效、位置参数冲突或 XML 属性名冲突 |
| `E_SVG_PATH`、`E_SVG_ANIMATION` | 路径数据、动画值及插值约束 |
| `E_TIMELINE` | 时间轴位置、参数及采样方式 |
| `E_SOUND_SYNTAX`、`E_AUDIO_CONTEXT` | 声音参数或声明位置 |
| `E_AUDIO_TIME`、`E_AUDIO_TIMING` | 非法时间、采样长度为零或共享时间轴设置冲突 |
| `E_AUDIO_SAMPLE`、`E_AUDIO_CLIP` | 波形函数、采样值、声道形式或混音峰值 |
| `E_EXPORT_TIME`、`E_EXPORT_UNSUPPORTED`、`E_EXPORT_IO` | 导出区间无效、HTML 不支持该内容或文件写入失败 |
| `E_RENDER` | 浏览器环境、渲染输入或 DOM 与来源映射不匹配 |
| `E_LOCATE` | 来源映射缺失或过期、ID 不唯一或元素位置无效 |
| `E_NAMESPACE`、`E_XML`、`E_REFERENCE` | 前缀、XML 合法性、静态引用 |
| `E_3D` | 空间块位置、镜头参数、索引、面几何、变换及投影错误 |
| `E_BACKEND` | 三维扩展缺失、版本不兼容、加载或执行失败 |
| `E_BUDGET` | 预算耗尽或取消 |

运行错误的 `bindings` 最多列出 12 个可见数值绑定，便于查看循环索引、几何参数等。非有限数用字符串表示。动画错误可含 `attribute`、从 0 开始的 `keyframe`、总数 `keyframe_count` 及回调失败时的归一化时间 `keyframe_time`。路径错误的 `subpath` 和 `segment` 从 1 开始，移动命令也占一段。`coordinate` 是出错分量，`value_offset` 是当前路径字符串内的字符偏移。三维采样的 `frame` 从 0 开始。

声音诊断中的 `track`、`event_index`、`sample_index`、`global_frame` 和 `channel` 分别表示声轨、事件序号、片段内采样序号、全局音频帧和声道，从 0 开始。`sample_time` 是片段内的秒数。

`mdct()` 解码错误可包含组号 `mdct_group`、组内帧号 `mdct_frame`、波形内的绝对频谱帧号 `mdct_absolute_frame` 和频点下标 `mdct_bin`，均从 0 开始。绝对频谱帧号等于组起点加组内帧号，与 `!sound` 的播放起点无关。

## SVG 元素反查

```bash
python -m vela build examples/filter.vela
python -m vela locate build/examples/filter.svg --id shadow
python -m vela locate build/examples/filter.svg --id shadow --path 2 1
python -m vela locate build/examples/filter.svg --index 3

python -m vela build examples/filter.vela -o filter.svg --manifest filter.json
python -m vela locate filter.svg --id shadow
```

在项目根目录运行 `locate`。对于项目构建在 `build/` 或 `release/` 下生成的 SVG，命令会自动找到元素映射。对于单独输出的 SVG，请在构建时保存清单。`locate` 会在同目录查找同名 JSON 文件，如 `filter.json`。显式指定的 `--manifest FILE` 优先于这两种方式。

`locate` 读取编译得到的 SVG 和源码文件，校验 SHA-256 摘要，返回一个 JSON 对象，包含 `index`、`name`、可选的 `id`、`file`、`line`、`column`、`offset` 和宏调用链 `calls`。无需重新编译或启动浏览器，也不执行脚本。

- 默认从根元素开始。可用 `--id` 指定唯一的 `id` 或 `xml:id`（不带 `#`），或用 `--index N` 指定元素前序编号，根为 0。
- 追加 `--path 2 1` 选择 `children[2].children[1]`，仅计算元素节点。上例选中第二个 `feMergeNode`。
- 查询以编译时的树为准。脚本修改 DOM 后，编号或路径可能失效。运行时新增节点和整文 `!raw-svg` 没有元素级来源映射。

当元素能关联到源码图元时，`locate` 会返回以下信息。渲染报告对隐藏后确实改变目标像素的图元提供这些详情。元素和实例编号仅对本次构建有效。

| 字段 | 含义 |
| --- | --- |
| `instance` | 源码图元的一次展开。多个投影片段可以共用此编号。 |
| `instances`、`callsite_instances` | 同一源码位置的展开实例数，以及其中最内层宏调用点相同的实例数。在 2D 模板合并前统计，同一次展开产生的多个投影片段只计一次。 |
| `calls[].args` | 进入宏时的参数绑定。 |
| `loops[]` | 循环位置、从 0 开始的迭代序号 `index`、本轮开始时的 `bindings` 及包围该循环的宏调用层数 `depth`。 |
| `fields` | 各最终生效字段在图元所在源码文件内的位置。`kind` 区分位置参数 `positional`、具名字段 `named` 和展开项 `spread`。值表达式与字段位置不同时，`value_offset` 给出其偏移。`binding` 给出直接引用的变量名，`overrides` 统计被覆盖的同名字段数。 |

[双峰索道](../examples/summit.vela) 中，`glazing` 的同一条 `rect` 语句绘制了两辆车上的八块玻璃。反查其中一块会得到 `instances=8` 和 `callsite_instances=2`。查看 `gondola` 的 `number` 参数即可区分两辆车。

开启 2D 复用后，`defs` 中的共享模板只保留代表实例的来源。查询实际的 `use` 元素可获得对应的宏参数和循环信息。

每层宏或循环检查前 16 个绑定，仅记录 `null`、布尔值、有限数和不超过 96 个字符的可打印字符串。名称超过 80 个字符的绑定会被略过。旧版原生 VM 的 `vm.capabilities.loop_context=false` 表示不提供循环信息。

## 渲染、差异检测与源码反查

普通编译不依赖浏览器。以下命令在仓库根目录运行。已有系统 Chromium 时可跳过第二行。

```bash
python -m pip install ".[render]"
python -m playwright install chromium
python -m vela render examples/pelican.vela --time 1.5 -o frame.png
python -m vela render examples/orbit.vela --time 2 --width 800 --height 600 --region 360 260 80 80 -o orbit.png --report hit.json
python -m vela diff examples/pelican.vela --time 0 0.25 --threshold 12 -o delta.png --report delta.json
python -m vela diff examples/pelican.vela --time 1.5 --against frame.png -o comparison.png
```

`render` 在指定秒数截取一帧，默认为 0。加 `--region X Y W H` 可反查矩形区域，坐标使用输出 PNG 像素，左上角为原点，输出保留完整画布。反查单个像素时把宽高设为 1。

输入 VELA 源码时，`diff` 只编译一次，在同一个 SVG 文档的两个时刻截图。适合检查循环接缝、前后景切换和短暂的闪烁。两张图先把 RGB 乘以透明度，再计算每个像素的 R、G、B、A 四个通道中最大的绝对差。严格大于 `--threshold` 的像素以红黄标出，阈值可取 0 至 255，默认 0。指定区域时仅统计和高亮区域内的差异。

使用 `--against frame.png` 时只给一个时间点。参考 PNG 必须与输出宽高一致，逐像素比较时不缩放、不对齐。反查只隐藏当前源文件的图元，保持参考图不变。报告中的 `reference_sha256` 可用来确认对照文件。

- `--width` 和 `--height` 可单独设置，另一边按画布比例计算。默认优先用无单位或 px 宽高，其次用 viewBox 尺寸，最后用 300 × 150。宽高范围为 1 至 8192，总像素数最多 16,777,216。
- 输入 VELA 源码时，`--report file.json` 保存结构化结果。用 `--report -` 写标准输出时须用 `-o` 指定 PNG 文件。省略报告时，反查结果摘要写入标准错误。`--json-errors` 仅在标准错误中输出诊断。
- `--probe N` 最多逐个隐藏 N 个候选图元并重新截图。默认 8，范围 0 至 64。设为 0 可以快速查看差异图。相交区域、笔画和候选框用于筛选，滤镜、蒙版、实例、混合及复合遮挡都可能影响排名。多个图元的贡献可重叠。
- 渲染器在新建的 Chromium 页面中定位 SMIL 和 CSS 动画，禁用文档脚本与外部资源，允许内嵌样式和 data 图片及字体。依赖脚本、外链或用户事件的播放效果需单独验证。使用结构化 VELA 输入，整文 `!raw-svg` 无法反查。浏览器、字体及取整精度可能影响像素比较。

| 报告字段 | 读法 |
| --- | --- |
| `times`、`actual_times` | 请求的秒数及浏览器返回的 SVG 播放时间 |
| `source_sha256`、`svg_sha256`、`seed`、`browser` | 对应的源文件、编译结果、随机种子和 Chromium 版本 |
| `region`、`bbox` | 分析区域和差异包围盒，均为左、上、右、下，右下端点不计入。没有差异时 `bbox` 为 null |
| `changed_pixels`、`max_delta` | 超阈值的像素数和区域内最大通道差 |
| `nodes` | 候选图元的名称、行列、偏移、宏调用链、相关 SMIL 动画及直接引用的定义。CSS 动画附名称和可能关联的样式节点 |
| `nodes[].projection` | 投影贴图的来源。显示同一贴图元素的多个投影片段合并探测，隐藏一次该元素即可测量各片段上的变化。 |
| `nodes[].fragments` | 合并探测的片段数。仅有一个片段时省略。 |
| `nodes[].content_candidates` | 普通 `use` 引用分组时，按几何位置筛选的候选子元素，每帧最多四个。像素统计针对该 `use` 实例。 |
| `overlap_pixels` | 候选包围框覆盖的目标像素数。单帧时目标是选区，双帧时目标是超阈值的像素 |
| `affected_pixels` | 隐藏候选图元后，至少一帧变化超过阈值的目标像素数 |
| `resolved_pixels` | 隐藏后两帧差值回到阈值以内的原差异像素数。该值只衡量此次干预的效果 |

例如，两个相同的不透明红色矩形完全重叠时，隐藏上层不会改变任何像素。`affected_pixels` 衡量隐藏元素产生的变化，无法据此推断可见比例。

### 比较两份 SVG

以《三次节拍》为例，在每次节拍和动画结束时核对开发版和发布版。

```bash
python -m vela build examples/beats.vela
python -m vela build examples/beats.vela --release
python -m vela diff build/examples/beats.svg --against release/examples/beats.svg --time 0 0.5 1.2 2 -o frames --report comparison.json
```

两个输入都应是 `.svg` 文件。Chromium 启动一次，每份 SVG 只加载一次，按 `--time` 中给出的秒数逐对取帧，保留顺序和重复时刻。两侧输出宽高必须一致，可同时指定 `--width` 和 `--height` 设置共同画布。此模式无需源码，`--probe` 和 `--manifest` 仅用于源码模式。

默认只将 JSON 写到标准输出，可用 `--report` 保存到文件。加 `-o frames` 可逐对保存两张原图和差异图，依次命名为 `000000-left.png`、`000000-right.png`、`000000-diff.png` 等。只比较一个时刻时，可用 `-o delta.png` 仅保存差异图。

| JSON 字段 | 读法 |
| --- | --- |
| `visual.frames` | 每对画面给出 `time`、两侧的 `actual_times`、`changed_pixels`、`bbox` 和 `max_delta`。沿用上面的 `--region` 和 `--threshold` 规则。`visual.changed_frames` 是有差异的画面对数，`visual.samples_equal` 只适用于采样时刻和选定区域。 |
| `svg.bytes_equal`、`svg.changes` | 文件字节是否相同与播放效果分开判断。变更记录给出可用的 `object_id`，`attributes` 列出修改前后的属性值。优先按 ID 匹配，其余按结构近似匹配。`svg.truncated` 表示报告有省略。 |
| `svg.changes[].animation` | 对 SMIL 动画，可根据 `before` 和 `after` 中可推算的 `begin`、`end` 和首周期 `key_times` 选择更多复核时刻，单位为秒。两侧 `values` 列表等长时，`changed_keys` 按下标列出变化的值和可推算的对应时刻。 |
| `audio.status` | 自动查找每份 SVG 旁的同名 `.wav`，比较格式和整段整数 PCM，忽略容器元数据。结果为 `equal`、`different`、`missing`（缺一份）、`absent`（两份都缺）或 `error`。后两种情况下 `audio.equal` 为 null。能定位时，`audio.first_different_frame` 给出首个不同采样帧的下标，从 0 开始。 |

## 随机生成与复现

`Math.random()` 在编译时取样。将下面的程序保存为 `stars.vela`。每颗星的位置和闪烁周期会写入 SVG，浏览器直接播放动画。

```vela
!vela 0.5;
svg "0 0 320 180" {
  rect 0 0 320 180 fill=#112640;
  for (let i=0;i<60;i++) {
    const x=Math.random()*320,y=Math.random()*180;
    circle $x $y 1 fill=white {
      animate opacity values="0.2;1;0.2" dur=$((1+Math.random()*3)+"s") repeatCount=indefinite;
    }
  }
}
```

```bash
python -m vela build stars.vela -o stars.svg --manifest stars.json
python -m vela build stars.vela --seed 42 -o stars-42.svg
python -m vela check --steps stars.vela --seed 42 --snapshot-dir snapshots
```

第一条命令自动选择种子，在 `stars.json` 的 `seed` 字段中记录实际值。若编译在取样后失败，错误诊断会给出种子，`--json-errors` 输出也包含 `seed`。将此值传给 `--seed` 可重现这次编译。后两条命令共用种子 42，便于对照输出和快照。使用相同源码、编译器版本、执行环境及选项复现作品。

`check`、`build`、`render`、`diff`、`export` 和 `optimize` 接受 `--seed`，范围为 0 至 9007199254740991 的整数。`optimize` 用同一种子核对原文与紧凑版，保留源码中的随机调用。单独编译优化结果时仍需传入相同的种子。Python 接口 `Compiler`、`compile_media`、`compile_svg`、`parse`、`optimize` 接受同名关键字，例如 `compile_svg(source, seed=42)`。

要让源码自行指定随机序列，可在取样前写 `!seed 42;`。这条指令从执行处开始生效，即使传入其他 `--seed` 也会从 42 重新取样。无参数的 `!seed;` 回到初始种子。详见[随机序列](spec_CN.md#54-随机序列)和[湖面倒影示例](../examples/reflection.vela)。

## 分步调试与来源追踪

`check --steps` 向标准输出写入事件，每行一个 JSON 对象。添加 `--snapshot-dir snapshots` 可将对应的 SVG 快照保存到 `snapshots/`。这个选项必须与 `--steps` 一起使用。前向引用在相应定义出现前会保留在 `pending` 中。

`syntax` 表示语法检查完成，`computed` 表示一条计算语句完成，`node` 表示节点或批次提交，`sound` 表示一个声音事件采样完成，`reference_pending` 表示出现待解析引用，`document` 表示文档完成。每次事件附当前 `pending` 列表、活动种子 `active_seed` 和该序列已取样的次数 `random_position`。已开始的父元素在调试快照中临时闭合。每次宏调用和直接视觉循环的一次迭代分别作为整体提交。快照不包含失败批次的一部分。空间块内收集几何时立即检查参数。投影完成后，`!space3d` 作为一批节点提交。清单把每个生成节点映射到源图元及宏调用链。

多文件编译中，`syntax` 在完成链接后发出。每个库文件初始化后发出一次 `module` 事件，内置标准库不产生此事件。节点来源、声音事件、调用栈与渲染反查报告使用各自文件内的 `file`、`line`、`column` 和 `offset`。诊断中的 `imports` 从入口起列出首次加载该文件的导入链。

编译 VELA 源码时，`check`、`build`、`render`、`diff` 和 `export` 可用 `--manifest 文件名` 保存 JSON 清单。标准输出空闲时可用 `--manifest -`。

| 字段 | 含义 |
| --- | --- |
| `source_sha256`、`output_sha256`、`output_bytes` | 源码和 SVG 的摘要、SVG 字节数 |
| `sources`、`project_sha256` | 多文件项目按首次读取顺序记录入口和依赖的项目内路径及源码摘要，再计算整份列表的摘要。`source_sha256` 只覆盖入口 |
| `audio` | 采样率、声道数、使用的声轨 `tracks`、选中的声轨 `selected_tracks`（`null` 为全部）、事件来源与时序、混音峰值、PCM 字节数和摘要。`optimized_events` 与 `cache_hits` 记录优化和复用次数。仅编译画面时，`skipped_events` 记录跳过的事件数，`sample_calls` 为实际采样数，未采样事件的声道数和未混音的峰值为 `null` |
| `strict_svg` | 是否启用全局 SVG 语义检查 |
| `timing`、`export` | `export` 命令记录画面时长类别、选段、实际时长、输出文件摘要与裁剪或补静音信息 |
| `budget_used` | 累计步数、估算分配字节数、节点计数、最终 SVG 字节数和声音事件、采样、混音帧数 |
| `syntax`、`backend`、`platform`、`serialization` | 入口文件声明的版本号、计算后端、平台和序列化方式 |
| `vm` | 计算后端的请求值 `requested` 和实际值 `used`。C++ 模式还记录扩展版本、已编译的语句块数和表达式数 |
| `backend3d` | `requested` 和 `used` 记录基础三维后端的请求值与实际选择。导入 `std:3d` 时，`stdlib` 为 `cpp`。另含构建信息与内核计数 |
| `projection_digits` | 三维投影坐标输出的小数位数上限 |
| `limits`、`steps`、`step_version` | 本次限制、执行步数和计数规则版本 |
| `seed`、`random_algorithm`、`random_calls` | 初始种子、算法版本（`splitmix64-v1`）和累计取样次数。未指定种子且没有取样时 `seed` 为 `null` |
| `active_seed`、`random_position` | 结束时的种子及自上次重置以来的取样次数 |
| `origins` | 按前序排列的节点名、源码偏移和调用链 |
| `inspection` | `elements` 将元素编号映射到 `instances` 中的实例编号，无对应实例时为 `null`。实例的 `header` 指向 `headers` 中共享的字段来源表。`frame` 指向 `frames` 中从 1 开始编号的 `[父帧编号, 绑定信息]`，0 表示链结束。 |
| `incremental` | 启用增量缓存时的复用统计 |
| `pending`、`duplicates` | 未解析引用与重复 ID |
| `opaque`、`runtime_checked` | 是否整文直出、是否验证了浏览器运行效果。编译清单中的后者始终为 `false`。浏览器观测数据单独写入 `--report` |

打开来源不明的 SVG 前应检查脚本及外部引用。

## 执行预算

以下限制适用于 `check`、`build`、`render`、`diff` 和 `export`。超出预算时报 `E_BUDGET`。`build` 和 `export` 检查输出的总字节数，包括文件和标准输出。

`--max-steps` 和 `--max-allocation` 的整数可加后缀 `M`，分别表示百万步和 MiB（1,048,576 字节）。裸整数、Python `Limits` 和 JSON 仍按步和字节计。

| 参数 | 默认上限 |
| --- | ---: |
| `--max-steps` | `200M`（2 亿步） |
| `--max-modules` | 256 个不同的依赖文件，入口不计入 |
| `--max-module-depth` | 入口到依赖的最长路径为 64 次导入 |
| `--max-source-bytes` | 入口与依赖的 UTF-8 源码合计 33,554,432 字节。相同模块只计一次 |
| `--max-depth` | 256 次调用，JSON 容器嵌套也以此为上限 |
| `--max-array` | 单个数组、对象、Map、Set、路径弧长索引或展开后的调用实参列表 1,000,000 项 |
| `--max-string` | 单个字符串 8,000,000 个 UTF-16 码元 |
| `--max-nodes` | 100,000 个节点 |
| `--max-output` | SVG 33,554,432 字节 |
| `--max-allocation` | `4096M`（累计分配估算 4 GiB） |
| `--max-audio-events` | 100,000 个声音事件 |
| `--max-audio-samples` | 全部事件累计 28,800,000 次波形采样 |
| `--max-audio-frames` | 14,400,000 帧，含静音区间 |
| `--max-export-bytes` | 每次构建或导出合计 134,217,728 字节，包括显式请求的清单，不含自动保存的元素映射 |

超过可配置的上限时，错误的 `budget` 给出指标、触发错误时的计数、上限和对应命令行选项。例如，`{"metric":"nodes","used":101,"limit":100,"option":"--max-nodes"}` 表示第 101 个节点触发限制。计数包括本次未获准的操作，批量操作可一次超过上限多项。优化前的中间输出也受预算限制。取消、宿主栈或系统内存限制不对应某个可调计数器。

清单中的 `step_version` 为 2。语句、表达式、调用、参数绑定、循环、解构、集合遍历、数组展开、排序和批量处理都计入预算。迭代器、回调和宏与主程序共用预算。三维顶点、面、遮挡候选、切分片段、动画采样和输出共用这些预算。分配预算采用解释器内部估算，实际进程内存还包括解析树、Python 运行时和输出缓存。极深嵌套还受 Python 栈限制。超越函数结果可能随平台数学库略有变化。命令行可用 Ctrl+C 中断。

## XML 导入与格式化

从编译后的 SVG 导入只能恢复画面，重新调节三维相机或编辑音轨需要保留原始 `.vela`。

`import-svg` 保留元素及属性 QName、命名空间声明、属性字符串、所有子节点顺序、混合文本、显式空白、注释、CDATA 和 PI。导入器实际编译并重新解析输出，核对结构。比较忽略属性排列、引号选择、实体写法和空元素写法。XML 声明不作为 PI，XML 换行按解析规则标准化。读取源字节或属性顺序的脚本可能观察到序列化差异。

对于只含普通文本的元素，`import-svg` 自动选择与正文无冲突的最短[原文块](spec_CN.md#23-文本转义与特殊节点)分隔符。`fmt` 会原样保留整个块，包括其中的注释和缩进。

结构化导入拒绝 DTD。可用[整文形式](spec_CN.md#1-执行模型)保留原文。此模式标记为 `opaque`，跳过结构和引用检查。格式化器按解析器记录的词法单元排版，移除 VELA 源码注释，保留字符串与显式 XML 注释。

## 精确优化

```bash
python -m pip install '.[optimize]'
python -m vela.tools.token_count
python -m vela optimize examples/smil.vela --encoding o200k_base -o small.vela
python -m vela build small.vela -o small.svg
```

`python -m vela.tools.token_count` 下载并校验分词数据，默认放在当前目录 `.cache/vela-tokenizers`。可设置 `VELA_TOKENIZERS` 指向其他目录。之后离线计数。静态输入的优化器尝试复用分号序列、字符串、相同子树和属性集合。每次比较完整源码的 Token 数并重新编译，只采用结构相同且成本降低的候选。算法按顺序搜索，不能保证全局最短。含计算语句的程序只比较原文和紧凑排版，避免重排副作用。含声音的程序同时核对 SVG 和音轨。

## Python 接口

从 `vela` 导入以下接口。`compile_media` 返回 `CompiledMedia`，各导出函数复用同一次求值，返回含文件路径、字节数、摘要与时长的 `ExportReport`。

| 调用 | 含义 |
| --- | --- |
| `compile_svg(source)` | 返回 SVG 字节，自动跳过可省略的音频计算。`Compiler(source).compile(svg_only=True)` 可同时保留编译清单。传入 `on_step` 时完整执行 |
| `media = compile_media(source, audio=AudioOptions())` | 音频默认值为 `sample_rate=48000, channels=2, clip="error", tracks=()`。`AudioOptions(tracks=(1, 2))` 只混合 1、2 轨 |
| `export_assets(media, path)` | 使用 `path` 作为文件名前缀 |
| `export_wav(media, path, start=0, duration=None)` | 写入 WAV，可选取片段 |
| `export_html(media, path, start=0, duration=None)` | 写入离线 HTML，可选取片段 |

`media.svg` 为 SVG 字节，`media.audio` 为 `None` 或 `AudioBuffer(sample_rate, channels, frames, pcm)`。`pcm` 是只读、左右声道交错的小端 float32 字节。`media.timing.kind` 为 `static`、`finite`、`indefinite` 或 `unknown`，`media.timing.end` 是有限动画的结束秒数。`media.manifest` 是编译清单。

下面的 `optimize` 调用需要先按上一节安装可选依赖并准备词表。

```python
from pathlib import Path
from vela import Compiler, Limits, VelaError, compile_svg, format_source, import_svg, optimize

source = import_svg(Path("examples/blink.svg").read_bytes())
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

`Compiler`、`compile_media`、`compile_svg` 和 `parse` 分别用 `backend` 选择虚拟机、`backend3d` 选择基础三维后端。`std:3d` 始终需要 C++ 扩展。两个参数都接受 `"python"`、`"cpp"` 和 `"auto"`，省略时遵循上述环境变量和默认值。`Compiler(source, profile3d=True)` 会在清单的 `backend3d.timings` 里记录各阶段的秒数。

安装渲染依赖后，可调用 `from vela.preview import inspect_frames`，再用 `png, report = inspect_frames(vm, output, [0, 0.25], threshold=12)` 获取 PNG 字节和报告字典。`output` 应为同一实例编译出的 SVG 字节。传入单个时间的列表可截取单帧。另传 `reference=Path("frame.png").read_bytes()` 可与参考 PNG 对比。

每次构造一个 `Compiler` 实例。`on_step(event, document)` 在步骤处同步调用，传入当前文档。需要历史快照时请在回调内调用 `serialize(document)` 保存字节。`cancel` 返回真时终止。`Parser(source).parse()` 返回源语法树，`parse(source)` 返回执行后的 XML 树。

### 观察宏调用和循环迭代

用 `observe` 可以检查一次宏调用的产出。下面验证 `cue` 中的动画和声音是否都沿用时间轴的起点 `1s`。

```python
from vela import Compiler

source = """!vela 0.5;
macro cue(x) {
  circle $x 20 6 { animate r values="6;12;6"; }
  !sound 50ms $(s=>.2*Math.sin(2*Math.PI*440*s));
}
svg "0 0 40 40" {
  !timeline begin=1s dur=200ms { cue(20); }
}"""
rows = []
Compiler(source, observe={"cue": rows.append}).compile()
row, = rows
circle, = row.nodes
sound, = row.sounds
assert float(circle.attributes["cx"]) == row.args["x"]
assert circle.children[0].attributes["begin"] == "1s"
assert sound.start_frame == sound.sample_rate
```

传入 `observe=callback` 可观察所有宏调用和视觉上下文中的循环迭代。传入映射时，用宏定义名选择宏，用 `None` 键选择循环。可用 `("lib.vela", "cue")` 指定定义文件，优先于单独的宏名，导入别名不影响选择。函数内部的循环不触发回调。每次选中的展开成功提交时，回调收到一个只读的 `vela.Expansion`，先子后父。后续错误仍可能导致编译失败，请在 `compile()` 成功后再检查收集到的结果。

- `name` 是宏名，`index` 是从 0 开始的循环序号，不适用的字段为 `None`。`id` 仅在本次编译中有效。`args` 映射记录宏参数或循环变量的初始绑定，沿用 [`locate` 的标量记录限制](#svg-元素反查)。`source` 映射用 `file`、`line`、`column` 和 `offset` 标出宏调用处或循环的位置。`definition` 标出宏的定义位置，循环时为 `None`。`parent` 提供上层展开的上下文（如有）。
- `nodes` 是整份 SVG 优化前输出的节点元组，可查看节点名 `name`、属性映射 `attributes`、子节点元组 `children`、文本 `value`、处理指令的目标名 `target` 和来源 `source`。收集三维几何时 `nodes` 为 `None`，在 `plane` 的二维内容中展开时仍为元组。
- `sounds` 是声音排期元组，包含 `source`、`track`、`index`、`start_frame`、`frames`、`sample_rate` 和 `sampled`，不含 PCM 数据。`sampled=False` 表示跳过了采样，无法据此判定静音。父级结果包含后代产出，统计时请避免重复计数。
- `timeline` 是进入展开时的外层时间轴，若无则为 `None`。可查看 `samples`、归一化时刻 `times`（元组或 `None`）和默认值映射 `defaults`。实际动画属性以输出节点为准。

启用观察后，`svg_only` 的采样规则、随机数序列和执行预算保持不变。编译清单不增加字段，也不会开启 `--steps`。增量编译会跳过可能使回调遗漏展开的片段复用。缺少循环上下文的旧版 C++ 虚拟机会在启用观察时报 `E_BACKEND`，可更新扩展或使用 `backend="python"`。

## 测试与复现

在仓库根目录运行。默认快速测试覆盖语言和编译器的主要功能，CI 执行完整回归。

```bash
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
echo '{"case_id":"orbit","program":"../examples/orbit.vela","svg":"../examples/orbit.svg"}' > .cache/cases.jsonl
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
