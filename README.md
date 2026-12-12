# VELA：AI Native 视觉绘图语言

**VELA（Vector Expression Language for Agents）** 是一种面向大语言模型设计的视觉描述语言，旨在通过对 SVG 进行语法重构与结构化抽象，在保留其视觉表达能力的同时，降低视觉生成过程中的 Token 消耗。

## 核心特性

- **Token-Efficient**　通过紧凑语法、位置参数和 Tokenizer-aware 关键字设计，减少表征冗余。
- **Compile-Time Computation**　支持编译期变量、函数、循环、条件分支和递归，用算法生成几何数据与动画关键帧。
- **Structural Abstraction**　通过属性复用、参数化宏和结构组合，让同一组样式或图形结构只需定义一次。
- **SVG Compatibility**　以完整保留 SVG 的表达能力为目标，支持几何、文本、渐变、滤镜和动画（Motion）等功能，通过确定性编译器生成标准 SVG。
- **Zero-Shot Friendly**　沿用 JavaScript 的常用语法，配合精简的标准库，旨在降低模型首次使用 VELA 时的学习成本和上下文开销。
- **Process-Verifiable**　支持逐步检查节点、跟踪引用和导出中间快照，为增量验证、视觉反馈和后续强化学习提供基础。

## 为什么需要 VELA？

SVG 用 XML 描述图形。直接生成 SVG 时，模型需要反复输出标签和属性名，还要逐项列出路径坐标、变换参数和动画关键帧。即使一组图形可以用简短的规则描述，展开后的 SVG 也可能很长。

VELA 将 SVG 作为编译目标。模型沿用 SVG 的元素名、属性名和文档树，用紧凑语法描述图形，用函数表达几何关系，用宏复用结构。编译器负责计算、展开和序列化，生成的 SVG 可以直接在浏览器中渲染和播放。

VELA 遵循 AI-Native 设计理念，利用通用大模型已有的编程知识，无需专门训练模型或定制 Tokenizer。以 `o200k_base` 为例，`function`、`macro`、`return` 这三个关键字单独编码时各占 1 个 Token，[模型指南](docs/model-guide.md)含三个可运行示例，正文共 759 个 Token。

### 代码示例 · 递归生成分形树

下面的 `branch` 宏在每个分叉点生成两条子枝。函数 `spread` 根据递归深度计算分叉角度，`...ink` 复用线条样式。递归深度降至零时，`bud` 在枝梢绘制花苞。

```vela
!vela 0.2;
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

<a href="examples/programs/branches.svg"><img src="examples/programs/branches.svg" alt="递归生成的五层分形树，深青色枝条末端有橙红色花苞" width="340"></a>

[查看 VELA 源码](examples/programs/branches.vela) · [查看编译后的 SVG](examples/programs/branches.svg)

将 `branch(5,48,spread)` 的递归深度从 5 调到 7，树枝从 31 条增加到 127 条，花苞从 32 个增加到 128 个。按 `o200k_base` 对完整文件计数，编译后的 SVG 从 **3,510** 增至 **14,521** 个 Token，两份 VELA 源码均为 **171 个 Token**。

**VELA 的核心目标是让模型以更少的 Token 表达更丰富的视觉信息。**

## 实际效果

### 海风顺行 · 鹈鹕骑自行车

<a href="examples/08-pelican.svg"><img src="examples/08-pelican.svg" alt="戴红围巾的白鹈鹕骑着红色自行车沿海岸前进，远处有灯塔和海鸟" width="600"></a>

[查看 VELA 源码](examples/08-pelican.vela) · [播放 SVG 动画](examples/08-pelican.svg) · [查看紧凑版](benchmarks/optimized/08-pelican.vela)

这段动画每 8 秒循环一次。鹈鹕的两条腿共用一个 `pose` 函数，两个脚踏相差半圈。编译器每圈采样 48 次，根据脚踏位置和固定的腿长计算膝盖与脚踝的坐标，生成腿部运动的关键帧。围巾的形变由 `ribbon` 函数按波形生成。

### Token 消耗对比

| 文件 | Unicode 字符数 | Token 数 | 比 SVG 少用的 Token | 节省比例 |
| --- | ---: | ---: | ---: | ---: |
| [编译后的 SVG](examples/08-pelican.svg) | 102,944 | 51,912 | — | — |
| [可读版 VELA](examples/08-pelican.vela) | 17,513 | 6,998 | 44,914 | **86.52%** |
| [紧凑版 VELA](benchmarks/optimized/08-pelican.vela) | 15,030 | 6,195 | 45,717 | **88.07%** |

使用 `tiktoken 0.14.0` 的 `o200k_base` 对《海风顺行》的三个完整文件分别计数。可读版包含注释、缩进、函数和宏定义。两版 VELA 编译出的 SVG 逐字节相同。

只将 `nearLeg` 和 `farLeg` 两处的采样次数从 48 改为 96，重新编译后，SVG 从 51,912 增至 **58,424** 个 Token，可读版 VELA 仍为 **6,998** 个 Token。

节省幅度取决于图形结构和创作方式。在另一组测试中，8 份已有 SVG 经自动导入和精确优化后，Token 总数从 13,375 降到 10,777，节省 **19.42%**。对于[只有五个采样点的曲线](examples/programs/curve.vela)，直接列出坐标比写出完整的细分算法更短。

[查看四种分词器的逐例结果、计数方法与渲染验证](docs/benchmarks.md)

## 快速开始

使用 Python 3.10 或更高版本，在仓库根目录检查并编译示例。两条命令都只依赖 Python 标准库。

```bash
python -m vela check examples/08-pelican.vela --strict-refs
python -m vela compile examples/08-pelican.vela -o pelican.svg
```

在浏览器中打开 `pelican.svg` 即可播放动画。[命令行指南](docs/usage.md)还介绍了分步检查、SVG 导入、格式化和 Token 优化。

## 示例与文档

| 主题 | VELA | SVG |
| --- | --- | --- |
| 渐变与复用 | [源码](examples/01-basics.vela) | [图形](examples/01-basics.svg) |
| SMIL 事件与运动 | [源码](examples/02-smil.vela) | [动画](examples/02-smil.svg) |
| CSS 动画 | [源码](examples/03-css.vela) | [动画](examples/03-css.svg) |
| 混合文本与命名空间 | [源码](examples/04-text-foreign.vela) | [图形](examples/04-text-foreign.svg) |
| 滤镜与前向引用 | [源码](examples/05-filter.vela) | [图形](examples/05-filter.svg) |
| 路径运动与脚本 | [源码](examples/06-script.vela) | [动画](examples/06-script.svg) |
| 移动小球 | [源码](examples/07-ball.vela) | [动画](examples/07-ball.svg) |
| 海风顺行 · 鹈鹕骑自行车 | [源码](examples/08-pelican.vela) | [动画](examples/08-pelican.svg) |
| 星轨花盘 · 参数解构、配色与分层旋转 | [源码](examples/programs/astrolabe.vela) | [动画](examples/programs/astrolabe.svg) |

更多编译期计算示例见[时钟刻度](examples/programs/ticks.vela)、[曲线细分](examples/programs/curve.vela)和[眨眼关键帧](examples/programs/blink.vela)。

[模型生成指南](docs/model-guide.md) · [语法规范](docs/spec.md) · [基础 API](docs/api.md) · [与 JavaScript 的常见差异](docs/javascript.md) · [命令行和 Python 接口](docs/usage.md) · [Token 基准报告](docs/benchmarks.md)
