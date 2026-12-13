# VELA：AI Native 视觉绘图语言

**VELA（Vector Expression Language for Agents）** 是一种面向大语言模型设计的视觉描述语言，旨在通过对 SVG 进行语法重构与结构化抽象，在保留其视觉表达能力的同时，降低视觉生成过程中的 Token 消耗。

<p align="center">
  <a href="examples/west-lake.svg"><img src="examples/west-lake.svg" width="800" alt="镜头环绕夕阳下的西湖湖心亭，乌篷船掠过前景，灯笼的倒影随水波起伏"></a>
  <br>
  <strong>湖心晚照</strong> · <a href="examples/west-lake.vela">VELA 源码</a> · <a href="examples/west-lake.svg">SVG 动画</a>
</p>

## 核心特性

- **Token-Efficient**　通过紧凑语法、位置参数和 Tokenizer-aware 关键字设计，减少表征冗余。
- **Compile-Time Computation**　支持编译期变量、函数、循环、条件分支和递归，用算法生成几何数据与动画关键帧。`Math.random()` 在编译时取样，`!seed` 可在源码中[重放随机序列](docs/spec.md#54-随机序列)。
- **Structural Abstraction**　通过属性复用、参数化宏和结构组合，让同一组样式或图形结构只需定义一次。
- **3D Graphics**　原生支持三维建模，可用三维图元和网格（Mesh）构建场景，设置光照、相机视角和环绕动画。
- **SVG Compatibility**　以完整保留 SVG 的表达能力为目标，支持几何、文本、渐变、滤镜和动画（Motion）等功能，编译为可直接渲染的标准 SVG。
- **Zero-Shot Friendly**　沿用 JavaScript 的常用语法，配合精简的标准库，旨在降低模型首次使用 VELA 时的学习成本和上下文开销。
- **Process-Verifiable**　支持逐步检查节点、跟踪引用和导出中间快照，为增量验证、视觉反馈和后续强化学习提供基础。

## 为什么需要 VELA？

SVG 用 XML 描述图形。直接生成 SVG 时，模型需要反复输出标签和属性名，还要逐项列出路径坐标、变换参数和动画关键帧。即使一组图形可以用简短的规则描述，展开后的 SVG 也可能很长。

VELA 将 SVG 作为编译目标。模型沿用 SVG 的元素名、属性名和文档树，用紧凑语法描述图形，用函数表达几何关系，用宏复用结构。编译器负责计算、展开和序列化，生成的 SVG 可以直接在浏览器中渲染和播放。

VELA 遵循 AI-Native 设计理念，利用通用大模型已有的编程知识，无需专门训练模型或定制 Tokenizer。以 `o200k_base` 为例，`function`、`macro`、`return` 这三个关键字单独编码时各占 1 个 Token。包含两个完整示例的[模型生成指南](docs/model-guide.md)共 999 个 Token，计数时去除文件末尾换行。

### 代码示例 · 递归生成分形树

下面的 `branch` 宏在每个分叉点生成两条子枝。函数 `spread` 根据递归深度计算分叉角度，`...ink` 复用线条样式。递归深度降至零时，`bud` 在枝梢绘制花苞。

```vela
!vela 0.3;
const ink={fill:"none",stroke:"#145764","stroke-linecap":"round"};
function spread(depth) { return 20+depth; }
macro bud() {
  circle 0 0 3 fill=#e86f47;
}
macro branch(depth,len,angle) {
  if (depth===0) { bud(); return; }
  line 0 0 0 $(-len) ...ink stroke-width=$(depth*0.8);
  for (const side of [-1,1]) {
    g transform=$(`translate(0 ${-len}) rotate(${angle(depth)*side})`) {
      branch(depth-1,len*.76,angle);
    }
  }
}
svg "-120 -165 240 180" {
  branch(5,48,spread);
}
```

<a href="examples/branches.svg"><img src="examples/branches.svg" alt="递归生成的五层分形树，深青色枝条末端有橙红色花苞" width="340"></a>

[查看 VELA 源码](examples/branches.vela) · [查看编译后的 SVG](examples/branches.svg)

将 `branch(5,48,spread)` 的递归深度从 5 调到 7，树枝从 31 条增加到 127 条，花苞从 32 个增加到 128 个。按 `o200k_base` 对完整文件计数，编译后的 SVG 从 **3,510** 增至 **14,521** 个 Token，两份 VELA 源码均为 **171 个 Token**。

**VELA 的核心目标是让模型以更少的 Token 表达更丰富的视觉信息。**

## 实际效果

### 海风顺行 · 鹈鹕骑自行车

<a href="examples/pelican.svg"><img src="examples/pelican.svg" alt="戴红围巾的白鹈鹕骑着红色自行车沿海岸前进，远处有灯塔和海鸟" width="600"></a>

[查看 VELA 源码](examples/pelican.vela) · [播放 SVG 动画](examples/pelican.svg) · [查看紧凑版](benchmarks/optimized/pelican.vela)

这段动画每 8 秒循环一次。鹈鹕的两条腿共用一个 `pose` 函数，两个脚踏相差半圈。编译器每圈采样 48 次，根据脚踏位置和固定的腿长计算膝盖与脚踝的坐标，生成腿部运动的关键帧。围巾的形变由 `ribbon` 函数按波形生成。

### 星轨花盘 · 三层旋转的曲线

<a href="examples/astrolabe.svg"><img src="examples/astrolabe.svg" alt="深蓝星空中，青绿、蓝紫和金色曲线交织成三层花瓣，在金色刻度环内旋转" width="520"></a>

[查看 VELA 源码](examples/astrolabe.vela) · [播放 SVG 动画](examples/astrolabe.svg) · [查看紧凑版](benchmarks/optimized/astrolabe.vela)

三层花盘共用一个 `plate` 宏。每层只需指定颜色、半径、花瓣数和转角。编译器为 28 片花瓣生成 252 条贝塞尔路径，再按角度排布 120 个刻度。浏览器播放三组 `animateTransform` 动画，24 秒后花盘回到初始图案。

### Orbit · 三维相机环绕

<a href="examples/orbit.svg"><img src="examples/orbit.svg" alt="相机环绕青色正二十面体，两条金色轨道随视角变化被遮住或显现" width="580"></a>

[查看 VELA 源码](examples/orbit.vela) · [播放 SVG 动画](examples/orbit.svg) · [查看紧凑版](benchmarks/optimized/orbit.vela)

在 `!space3d` 中，12 个顶点和 20 个三角面构成正二十面体，两条金色轨道各用一个 `circle` 描述。`!orbit 360 dur=8s samples=120;` 让相机在 8 秒内环绕一周。编译器逐帧计算投影和遮挡，用椭圆弧画出轨道的可见部分，生成浏览器可直接播放的 SVG 动画。

### Token 消耗对比

| 作品 | 完整文件 | Unicode 字符数 | Token 数 | 比 SVG 少用的 Token | 节省比例 |
| --- | --- | ---: | ---: | ---: | ---: |
| 海风顺行 | [编译后的 SVG](examples/pelican.svg) | 102,944 | 51,912 | — | — |
| | [可读版 VELA](examples/pelican.vela) | 17,513 | 6,998 | 44,914 | **86.52%** |
| | [紧凑版 VELA](benchmarks/optimized/pelican.vela) | 15,030 | 6,195 | 45,717 | **88.07%** |
| 星轨花盘 | [编译后的 SVG](examples/astrolabe.svg) | 44,749 | 20,356 | — | — |
| | [可读版 VELA](examples/astrolabe.vela) | 2,634 | 961 | 19,395 | **95.28%** |
| | [紧凑版 VELA](benchmarks/optimized/astrolabe.vela) | 2,100 | 863 | 19,493 | **95.76%** |
| Orbit | [编译后的 SVG](examples/orbit.svg) | 253,178 | 121,246 | — | — |
| | [可读版 VELA](examples/orbit.vela) | 1,498 | 653 | 120,593 | **99.46%** |
| | [紧凑版 VELA](benchmarks/optimized/orbit.vela) | 1,271 | 609 | 120,637 | **99.50%** |

使用 `tiktoken 0.14.0` 的 `o200k_base` 对每个完整文件独立计数，包含源码中的注释、缩进、函数和宏定义。每幅作品都以自身编译出的 SVG 为基准。两种排版的 VELA 编译结果逐字节相同。三维动画的 SVG 包含逐次采样的投影坐标，表中数字衡量模型生成源码和完整展开结果的长度差异，不能据此推断文件传输成本。

调整一个参数就能增加画面细节，源码的 Token 数可以保持不变。

- **海风顺行**　把两条腿每圈的采样次数从 48 调到 96，SVG 从 51,912 增至 **58,424** 个 Token，可读版 VELA 仍为 **6,998** 个。
- **星轨花盘**　把每片花瓣的曲线数从 9 调到 18，SVG 从 20,356 增至 **30,940** 个 Token，可读版 VELA 仍为 **961** 个。
- **Orbit**　把相机环绕一周的采样次数从 120 调到 240，SVG 从 121,246 增至 **227,555** 个 Token，可读版 VELA 仍为 **653** 个。

节省幅度取决于图形结构和创作方式。在另一组测试中，8 份已有 SVG 经自动导入和精确优化后，Token 总数从 13,375 降到 10,777，节省 **19.42%**。对于[只有五个采样点的曲线](examples/curve.vela)，直接列出坐标比写出完整的细分算法更短。

[查看历史基准报告中的四套词表、逐例计数与渲染验证](benchmarks/README.md)

## 快速开始

使用 Python 3.10 或更高版本，在仓库根目录检查并编译示例。两条命令都只依赖 Python 标准库。

```bash
python -m vela check examples/pelican.vela --strict-refs
python -m vela compile examples/pelican.vela -o pelican.svg
```

在浏览器中打开 `pelican.svg` 即可播放动画。[命令行指南](docs/usage.md)还介绍了分步检查、SVG 导入、格式化和 Token 优化。

对于高密度网格和多帧相机动画，可用 `python -m pip install ./native` 安装可选的 [C++20 三维加速后端](docs/native-3d.md)。安装后自动启用，已有的 VELA 源码和编译命令都可以继续使用。

## 示例与文档

[examples/](examples/) 中的每份 `.vela` 源码都配有同名的 `.svg` 编译结果。

| 示例 | VELA 源码 | 编译结果 |
| --- | --- | --- |
| 湖心晚照 | [三维环绕与水面反射](examples/west-lake.vela) | [动画](examples/west-lake.svg) |
| 海风顺行 | [运动学与关键帧采样](examples/pelican.vela) | [动画](examples/pelican.svg) |
| 星轨花盘 | [参数解构与分层旋转](examples/astrolabe.vela) | [动画](examples/astrolabe.svg) |
| Orbit | [相机环绕与方向光照](examples/orbit.vela) | [动画](examples/orbit.svg) |
| 甜甜圈 | [环面网格与隐藏线消除](examples/visibility.vela) | [图形](examples/visibility.svg) |
| 湖光 | [用相同随机种子生成山脊与倒影](examples/reflection.vela) | [图形](examples/reflection.svg) |
| 圆的半径 | [变量插值](examples/insertion.vela) | [图形](examples/insertion.svg) |
| 共用画笔 | [属性展开](examples/pen.vela) | [图形](examples/pen.svg) |
| 渐变与裁剪 | [宏与图形复用](examples/basics.vela) | [图形](examples/basics.svg) |
| 时钟刻度 | [循环与条件表达式](examples/ticks.vela) | [图形](examples/ticks.svg) |
| 分形树 | [递归与回调](examples/branches.vela) | [图形](examples/branches.svg) |
| 曲线细分 | [几何计算与递归](examples/curve.vela) | [图形](examples/curve.svg) |
| 移动小球 | [起点与终点计算](examples/ball.vela) | [动画](examples/ball.svg) |
| 摆动指针 | [旋转关键帧](examples/rotate.vela) | [动画](examples/rotate.svg) |
| 眨眼 | [路径动画与裁剪](examples/blink.vela) | [动画](examples/blink.svg) |
| SMIL 事件 | [时间依赖与点击触发](examples/smil.vela) | [动画](examples/smil.svg) |
| CSS 动画 | [共用路径与模板字符串](examples/css.vela) | [动画](examples/css.svg) |
| 路径运动与脚本 | [运动路径与点击事件](examples/script.vela) | [动画](examples/script.svg) |
| 滤镜与渐变 | [前向引用与滤镜合成](examples/filter.vela) | [图形](examples/filter.svg) |
| SVG 与 XHTML | [混合文本与命名空间](examples/text-foreign.vela) | [图形](examples/text-foreign.svg) |

| 文档 | 用途 |
| --- | --- |
| [模型生成指南](docs/model-guide.md) | 可直接提供给模型的英文规则和完整示例 |
| [VELA 0.3 语言规范](docs/spec.md) | 查阅 SVG 映射、编译期语义、[内置 API](docs/spec.md#7-内置-api) 和 [JavaScript 兼容边界](docs/spec.md#8-javascript-兼容边界) |
| [编译器使用说明](docs/usage.md) | 安装、CLI、Python 接口、诊断、调试、导入、优化与测试 |
