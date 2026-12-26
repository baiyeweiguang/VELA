# VELA · 面向 AI 智能体的图形与音频语言

[English](README.md) · **简体中文**

**VELA（Vector Expression Language for Agents）** 让 AI 智能体用同一份源码绘制图形、编排动画和合成声音。编译器输出标准 SVG 和 WAV 文件，并能在每次修改后检查作品是否仍满足源码中声明的约束。

<p align="center">
  <a href="examples/west-lake.svg"><img src="examples/west-lake.svg" width="800" alt="镜头环绕夕阳下的西湖湖心亭，乌篷船掠过前景，灯笼的倒影随水波起伏"></a>
  <br>
  <strong>湖心晚照</strong> · <a href="examples/west-lake.vela">VELA 源码</a> · <a href="examples/west-lake.svg">SVG 动画</a>
</p>

## 六大设计理念

| 设计理念 | 在创作中的体现 |
| --- | --- |
| **Compact · 紧凑** | 用位置参数和共享样式减少重复。比如 `circle 0 0 3 ...ink;` 一行就能写清圆心、半径和样式。 |
| **Expressive · 表达力** | 用函数描述对象之间的关系。[顺风邮路](examples/pelican.vela)中，鹈鹕双腿的弯曲角度由脚踏板的位置决定。 |
| **Observable · 可观测** | 从 [SVG 元素反查源码](docs/usage_CN.md#svg-元素反查)，或[逐次查看宏调用](docs/usage_CN.md#观察宏调用和循环迭代)生成了哪些图形。 |
| **Editable · 可编辑** | 用 `!params` 声明可独立调整的参数。在[透视投影示例](examples/verification/projection.vela)中，调整 `tone` 就能改变音色，动画保持不变。 |
| **Verifiable · 可验证** | 证明[一组圆在整个参数域内互不相交](examples/verification/geometry.vela)，也可以检查[导出的动画](examples/verification/ring.vela)在关键帧之间是否超出误差上限。 |
| **Zero-Shot Friendly · 零样本友好** | 沿用模型熟悉的 SVG 元素名和 JavaScript 语法。[模型生成指南](docs/model-guide.md)在 1,000 个 Token 以内讲清基本规则。 |

按 `o200k_base` 计数，模型生成指南共 993 个 Token（不含文件末尾换行）。`function`、`macro` 和 `return` 单独编码时各占 1 个 Token。

## 语言功能

- **SVG**　沿用 SVG 的元素名、属性和文档树，编译器将程序展开为浏览器可直接渲染的标准 SVG。
- **编译期计算**　用变量、函数、循环、条件分支和递归生成几何数据与动画关键帧。
- **结构复用**　用属性展开共享样式，用参数化宏定义图形，通过[模块](docs/spec_CN.md#11-模块)跨文件复用函数、组件和音色。
- **三维图形**　用 [`std:3d`](docs/std-3d_CN.md) 构建网格和曲线，设置相机、材质、光源、阴影、轮廓线和[矢量纹理](docs/spec_CN.md#98-网格贴图)。
- **动画与音频**　用[时间轴](docs/spec_CN.md#25-时间轴与函数采样)同步关键帧和随时间变化的函数。用 [`std:audio`](docs/std-audio_CN.md) 合成声音，通过 `!sound` 编排[多轨音频](examples/audio/)，支持[按轨导出 WAV 或生成 MP4](docs/usage_CN.md#音画导出)。
- **编译期验证**　用 [`!verify`](docs/verification_CN.md) 检查当前构建，用 `!verify ideal` 验证整个参数域，用 `!verify artifact` 检查导出的 SVG 或 WAV。可验证整个动画的间距、接触和包含关系，并将反例定位到时刻和源码。[`vela check --visual`](docs/verification_CN.md#自动视觉巡检) 可抽查排版和运动风险。

## 递归生成分形树

`branch` 宏画出一段树枝，再递归生成两条更短的子枝。`spread` 根据剩余深度计算分叉角度。深度降至零时，宏调用 `bud` 画出花苞，结束递归。

```vela
!vela 0.8;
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

## 实际效果

<table>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/pelican.svg"><img src="examples/pelican.svg" width="100%" alt="系着红围巾的鹈鹕骑自行车沿海岸送信"></a><br>
      <strong>顺风邮路</strong>　<a href="examples/pelican.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/pelican.svg">SVG</a><br>
      编译器验证鹈鹕的双脚在 10 秒循环中始终贴合踏板。
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/summit.svg"><img src="examples/summit.svg" width="100%" alt="红色与青色缆车在雪山前交会，先后经过索道支架"></a><br>
      <strong>双峰索道</strong>　<a href="examples/summit.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/summit.svg">SVG</a><br>
      车窗与标志贴在三维车厢上，随车穿过支架。
    </td>
  </tr>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/3d/twilight-beacon.svg"><img src="examples/3d/twilight-beacon.svg" width="100%" alt="暮色中，灯塔的光束扫过海面，帆船随波起伏"></a><br>
      <strong>暮色灯塔</strong>　<a href="examples/3d/twilight-beacon.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/3d/twilight-beacon.svg">SVG</a><br>
      三维点光源与光束同步旋转，照亮塔顶的栏杆。
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/3d/moon-jelly.svg"><img src="examples/3d/moon-jelly.svg" width="100%" alt="蓝紫色的发光水母舒展伞盖，半透明的口腕在身后飘动"></a><br>
      <strong>月光水母</strong>　<a href="examples/3d/moon-jelly.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/3d/moon-jelly.svg">SVG</a><br>
      触须沿空间曲线摆动，四条半透明的口腕像丝带一样扭转。
    </td>
  </tr>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/astrolabe.svg"><img src="examples/astrolabe.svg" width="100%" alt="青绿、蓝紫和金色曲线交织成三层花瓣，在刻度环内旋转"></a><br>
      <strong>星轨花盘</strong>　<a href="examples/astrolabe.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/astrolabe.svg">SVG</a><br>
      三层花瓣共用一个宏，各自旋转。
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/3d/planetary-reducer.svg"><img src="examples/3d/planetary-reducer.svg" width="100%" alt="行星减速器沿轴向展开，露出太阳轮、三颗行星轮和行星架"></a><br>
      <strong>单级行星减速器</strong>　<a href="examples/3d/planetary-reducer.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/3d/planetary-reducer.svg">SVG</a><br>
      八组零件依次分离再复位，端视图展示齿轮的啮合关系。
    </td>
  </tr>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/dial.svg"><img src="examples/dial.svg" width="100%" alt="橙色指针往复摆动，青色弧线随指针伸缩"></a><br>
      <strong>仪表盘</strong>　<a href="examples/dial.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/dial.svg">SVG</a><br>
      指针和弧线共用一条时间轴与同一个运动函数。
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/crane-lantern.svg"><img src="examples/crane-lantern.svg" width="100%" alt="月夜湖边，一只青色蝴蝶绕着绘有丹顶鹤的灯笼飞行"></a><br>
      <strong>月下鹤灯</strong>　<a href="examples/crane-lantern.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/crane-lantern.svg">SVG</a><br>
      鹤纹沿灯笼曲面展开，蝴蝶绕到灯后时被灯身遮住。
    </td>
  </tr>
</table>

### Token 对比

**源码与编译产物**　[顺风邮路](examples/pelican.vela)的 VELA 源码为 **16,038 tokens**，经 `vela fmt --compact` 压缩后为 15,079 tokens。两者编译出的 [SVG 动画](examples/pelican.svg)完全相同，均为 138,735 tokens。

**直接编写 SVG 与 VELA**　我们从星轨花盘和 Orbit 中各截取 16 张 PNG，让两个独立的模型会话各复现一段。模型根据画面、采样时间和循环时长直接编写 SVG，可以使用 `<use>`、CSS 和 SMIL。两个会话都没有看过原作的 VELA 源码或编译后的 SVG。

| 作品 | 直写 SVG | 可读版 VELA | Token 差值 | 相对变化 | 紧凑版 VELA |
| --- | ---: | ---: | ---: | ---: | ---: |
| 星轨花盘 | 3,821 | [899](examples/astrolabe.vela) | -2,922 | **-76.47%** | 799 |
| Orbit | 6,124 | [422](examples/orbit.vela) | -5,702 | **-93.11%** | 390 |

用 `tiktoken 0.14.0` 的 `o200k_base` 对完整源码计数，包含注释、空白和导入语句。Orbit 用内置的 `icosahedron(2)` 生成正二十面体，计数不含标准库实现。差值为可读版 VELA 减去直写 SVG，相对变化以直写 SVG 为基准。紧凑版由 `vela fmt --compact` 生成，仅供参考。

两种实现的画面和运动细节有差异。例如，Orbit 的直写 SVG 用二维关键帧近似多面体的旋转和轨道遮挡，VELA 则直接描述三维模型和相机运动。这组数字只比较源码长度，不能据此推算同等画质下的普遍节省比例。

## 快速开始

把完整的 [VELA Skill 目录](skills/vela/) 交给 Agent，就可以直接说「用 VELA 画一艘随波起伏的小船，给我 `.vela` 源码和 SVG 动画。」

在仓库根目录用 [Rust 稳定版](https://rustup.rs/) 安装独立的 VELA 0.8 命令行工具。它内置三维、音频和图像标准库，无需 Python。

```bash
cargo install --path crates/vela-cli --locked
vela build examples/pelican.vela --strict-refs --strict-svg
```

用鹈鹕翅膀的 [SVG 元素 ID 反查源码](docs/usage_CN.md#svg-元素反查)。

```bash
vela locate build/examples/pelican.svg --id steeringWing
```

[音乐圆环](examples/verification/ring.vela)每圈分成 71 段时，径向偏差在 0.1 px 以内。改为 `K=64` 后，编译器会定位到两个关键帧之间偏差达到 0.12045 px 的时刻。

```bash
vela check examples/verification/ring.vela --param K=71
```

如需 [Python 接口](docs/usage_CN.md#python-接口)，运行 `python -m pip install .`。它调用同一个 Rust 编译器。可选工具 [`inspect_frames`](docs/usage_CN.md#检查编译产物) 可根据播放时刻和像素坐标找出影响该像素的图元。

只需要一份 SVG 时，可用 `vela build examples/pelican.vela -o pelican.svg`。

[夜风铃](examples/modules/main.vela)的[摆动动画](examples/modules/chimes.vela)和[敲击声](examples/modules/music.vela)共用一份乐谱。运行 `vela build examples/modules/main.vela -O1 --stats` 即可[增量构建](docs/usage_CN.md#增量构建) SVG 和 WAV。运行 `vela export examples/modules/main.vela -O1 -o chimes.html` 可生成[离线音画播放器](docs/usage_CN.md#编译多文件项目)。

编译三维动画时，添加 `-O1` 可压缩 SVG 并保留原有切帧时刻，`-O2` 还可通过插值减少关键帧。详见[压缩 SVG 动画](docs/usage_CN.md#压缩-svg-动画)。

绘制静态二维图案时，使用 `-O1 --optimize-2d` 可让编译器自动[复用重复的图形、路径和样式](docs/usage_CN.md#复用静态二维图形)。

## 示例与文档

[examples/](examples/) 顶层收录 18 组 `.vela` 源码和同名的 `.svg` 编译结果。[三维示例](examples/3d/README_CN.md)展示了水母、海岛灯塔和行星减速器的建模与动画。

| 示例 | VELA 源码 | 编译结果 |
| --- | --- | --- |
| 湖心晚照 | [相机投影、倒影与涟漪](examples/west-lake.vela) | [动画](examples/west-lake.svg) |
| 双峰索道 | [独立运动、动态光照与三维平面贴图](examples/summit.vela) | [动画](examples/summit.svg) |
| 暮色山行 | [轨道弧长采样与车厢矩阵变换](examples/viaduct.vela) | [动画](examples/viaduct.svg) |
| 月下鹤灯 | [曲面 UV 贴图、动态裁剪与非均匀采样](examples/crane-lantern.vela) | [动画](examples/crane-lantern.svg) |
| 顺风邮路 | [逆运动学与 SVG 锚点验证](examples/pelican.vela) | [动画](examples/pelican.svg) |
| 星轨花盘 | [参数化宏与分层旋转](examples/astrolabe.vela) | [动画](examples/astrolabe.svg) |
| Orbit | [相机环绕与轨道遮挡](examples/orbit.vela) | [动画](examples/orbit.svg) |
| 仪表盘 | [共享关键帧时间、函数采样与缓动曲线](examples/dial.vela) | [动画](examples/dial.svg) |
| 三次节拍 | [共用节拍表的动画与声音](examples/beats.vela) | [无声动画](examples/beats.svg) |
| 贝塞尔曲线 | [自适应细分与小球轨迹](examples/curve.vela) | [动画](examples/curve.svg) |
| 眨眼 | [路径关键帧与裁剪](examples/blink.vela) | [动画](examples/blink.svg) |
| 星球与卫星 | [CSS 运动路径与点击暂停](examples/css.vela) | [交互动画](examples/css.svg) |
| SMIL 事件 | [时间轴、事件衔接与点击触发](examples/smil.vela) | [交互动画](examples/smil.svg) |
| 甜甜圈 | [环面网格与隐藏线消除](examples/visibility.vela) | [图形](examples/visibility.svg) |
| 湖光 | [用相同随机种子生成山脊与倒影](examples/reflection.vela) | [图形](examples/reflection.svg) |
| 分形树 | [递归与回调](examples/branches.vela) | [图形](examples/branches.svg) |
| 滤镜与渐变 | [点列数组、前向引用与滤镜合成](examples/filter.vela) | [图形](examples/filter.svg) |
| SVG 与 XHTML | [混合文本与命名空间](examples/text-foreign.vela) | [图形](examples/text-foreign.svg) |

复现湖心晚照时加 `--projection-digits 2`，双峰索道和月下鹤灯用 `--projection-digits 2 -O1`。其余示例使用默认参数。

| 文档 | 用途 |
| --- | --- |
| [模型生成指南](docs/model-guide.md) | 可直接提供给模型的英文规则和完整示例 |
| [VELA 语言规范](docs/spec_CN.md) | 查阅 SVG 映射、编译期语义、[内置 API](docs/spec_CN.md#7-内置-api) 和 [JavaScript 兼容边界](docs/spec_CN.md#8-javascript-兼容边界) |
| [编译期验证](docs/verification_CN.md) | 参数域、证明范围、反例和[编辑保护](docs/verification_CN.md#检查和编辑保护) |
| [编译器使用说明](docs/usage_CN.md) | 安装、CLI、Python 接口、诊断、调试、导入、优化与[测试](docs/usage_CN.md#测试与复现) |
| [`std:3d`](docs/std-3d_CN.md) | 网格、曲线、曲面、投影与[三维渲染](docs/std-3d_CN.md#三维渲染) |
| [`std:audio`](docs/std-audio_CN.md) | 振荡器、包络、混音、效果器、[WAV 读取](docs/std-audio_CN.md#导入配音)、PCM 和 MDCT |
| [`std:image`](docs/std-image_CN.md) | 将 PNG、JPEG 或 WebP 嵌入 SVG，无需 Node.js |
| [JavaScript 互操作](docs/interop_CN.md) | 用 `--node` 在编译期调用可信的本地 JavaScript 和 npm 函数 |
