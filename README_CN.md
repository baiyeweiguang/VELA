# VELA · 面向 AI 智能体的图形与音频语言

[English](README.md) · **简体中文**

**VELA（Vector Expression Language for Agents）** 让 AI 智能体用同一份源码绘制图形、编排动画和合成声音。

**VELA 0.9** 将源码编译成[可复用的场景程序](docs/scene_CN.md)。多个智能体可从同一版本独立修改、复用几何，并指定时间、状态、相机、视口或局部区域查看画面。矢量导出、原生取帧和音频使用同一个程序。

<p align="center">
  <a href="examples/west-lake.svg"><img src="examples/west-lake.svg" width="800" alt="镜头环绕夕阳下的西湖湖心亭，乌篷船掠过前景，灯笼的倒影随水波起伏"></a>
  <br>
  <strong>湖心晚照</strong> · <a href="examples/west-lake.vela">VELA 源码</a> · <a href="examples/west-lake.svg">SVG 动画</a>
</p>

## 六大设计理念

| 设计理念 | 在创作中的体现 |
| --- | --- |
| **Compact · 紧凑** | 用位置参数和共享样式减少重复。比如 `circle! 0 0 3 ...$ink;` 一行就能写清圆心、半径和样式。 |
| **Expressive · 表达力** | 用函数描述对象之间的关系。[顺风邮路](examples/pelican.vela)中，鹈鹕双腿的弯曲角度由脚踏板的位置决定。 |
| **Observable · 可观测** | 从 [SVG 元素反查源码](docs/usage_CN.md#svg-元素反查)，或[逐次查看宏调用](docs/usage_CN.md#观察宏调用和循环迭代)生成了哪些图形。 |
| **Editable · 可编辑** | 用 `params!` 声明可独立调整的参数。在[透视投影示例](examples/verification/projection.vela)中，调整 `tone` 就能改变音色，动画保持不变。 |
| **Verifiable · 可验证** | 证明[一组圆在整个参数域内互不相交](examples/verification/geometry.vela)，也可以检查[音乐圆环](examples/verification/ring.vela)中每个音符的起始时间误差是否都在半个采样周期以内。 |
| **Zero-Shot Friendly · 零样本友好** | 沿用模型熟悉的 SVG 元素名和 JavaScript 表达式，阅读[模型生成指南](docs/model-guide.md)即可开始创作。 |

## 语言功能

- **SVG**　沿用 SVG 的元素名、属性和文档树，编译器将程序展开为浏览器可直接渲染的标准 SVG。
- **编译期计算**　用变量、函数、循环、条件分支和递归生成几何数据与动画关键帧。
- **结构复用**　在具名 `g` 内使用局部坐标，让子元素共用变换。通过[模块](docs/spec_CN.md#11-模块)跨文件复用参数化宏。
- **三维图形**　用 [`std:3d`](docs/std-3d_CN.md) 构建网格和曲线，设置相机、材质、光源、阴影、轮廓线和[矢量纹理](docs/spec_CN.md#98-网格贴图)。
- **动画与音频**　用 [`time`、`timeline` 和 `keyframes`](docs/spec_CN.md#24-动画与数组) 驱动画面，导出 MP4 时直接按帧取样。用 [`std:audio`](docs/std-audio_CN.md) 合成声音，通过 `sound!` 编排[多轨音频](examples/audio/)，支持[按轨导出 WAV 或生成 MP4](docs/usage_CN.md#音画导出)。
- **编译期验证**　用 [`verify!`](docs/verification_CN.md) 检查当前构建，用 `verify! ideal` 验证整个参数域，用 `verify! artifact` 检查导出的 SVG 或 WAV。可验证整个动画的间距、接触和包含关系，并将反例定位到时刻和源码。

## 递归生成分形树

`branch` 宏画出一段树枝，再递归生成两条更短的子枝。`spread` 根据剩余深度计算分叉角度。深度降至零时，宏调用 `bud` 画出花苞，结束递归。

```vela
vela! 0.9;
const ink={fill:"none",stroke:"#145764","stroke-linecap":"round"};
function spread(depth) { return 20+depth; }
macro bud() {
  circle! 0 0 3 fill=#e86f47;
}
macro branch(depth,len,angle) {
  if (depth===0) { bud(); return; }
  line! 0 0 0 $(-len) ...$ink stroke-width=$(depth*0.8);
  for (const side of [-1,1]) {
    g! transform=$(`translate(0 ${-len}) rotate(${angle(depth)*side})`) {
      branch(depth-1,len*.76,angle);
    }
  }
}
svg! "-120 -165 240 180" {
  branch(5,48,spread);
}
```

<a href="examples/branches.svg"><img src="examples/branches.svg" alt="递归生成的五层分形树，深青色枝条末端有橙红色花苞" width="340"></a>

[查看 VELA 源码](examples/branches.vela) · [查看编译后的 SVG](examples/branches.svg)

将 `branch(5,48,spread)` 的递归深度从 5 调到 7，树枝从 31 条增加到 127 条，花苞从 32 个增加到 128 个。

## 实际效果

这些 SVG 在浏览器中自动播放。要使用交互按钮，请在浏览器中单独打开 SVG 文件。

<table>
  <tr>
    <td width="43%" align="center" valign="top">
      <a href="examples/pelican.svg"><img src="examples/pelican.svg" width="100%" alt="系着红围巾的鹈鹕骑自行车沿海岸送信"></a><br>
      <strong>顺风邮路</strong>　<a href="examples/pelican.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/pelican.svg">SVG</a><br>
      编译器验证两个踏板沿固定半径运动，一圈后各自回到起点。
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
      指针和弧线共用同一个带缓动的角度值。
    </td>
    <td width="57%" align="center" valign="top">
      <a href="examples/crane-lantern.svg"><img src="examples/crane-lantern.svg" width="100%" alt="月夜湖边，一只青色蝴蝶绕着绘有丹顶鹤的灯笼飞行"></a><br>
      <strong>月下鹤灯</strong>　<a href="examples/crane-lantern.vela">VELA</a>&nbsp;·&nbsp;<a href="examples/crane-lantern.svg">SVG</a><br>
      鹤纹沿灯笼曲面展开，蝴蝶绕到灯后时被灯身遮住。
    </td>
  </tr>
</table>

## 快速开始

把完整的 [VELA 技能目录](skills/vela/) 交给智能体，让它画一艘随波起伏的小船，交付源码和第 2 秒的预览图。

安装[稳定版 Rust](https://rustup.rs/) 后，在仓库根目录运行以下命令。先试试[三次节拍](examples/beats.vela)，小球每次经过标记时都会响起一个音符。

```bash
cargo install --path crates/vela-cli --locked
vela check examples/beats.vela --strict-refs --strict-svg
vela build examples/beats.vela
vela export build/examples/beats.vprog -o beats.html

要调用宿主函数，先在 VELA 中声明 `extern function add(a,b);`，再用宿主 SDK 注册。参见[宿主函数](docs/spec_CN.md#宿主函数)和[脚本示例](tests/extern/src/extern.vela)。
上手指南见 [JavaScript](docs/extern/javascript.md)、[Python](docs/extern/python.md) 和 [C](docs/extern/c.md)。
```

`check` 检查程序及其声明的约束。`build` 将程序保存到 `build/examples/beats.vprog`，其中包含源码和导入的 VELA 模块。时间、状态与参数留到观察时指定，外部资源仍需单独提供。

`export` 接受 `.vela` 或 `.vprog` 文件。省略输出路径时，项目默认导出 SVG，有声音时还会导出 WAV。用 [`locate`](docs/usage_CN.md#svg-元素反查) 反查第一个标记是在哪一轮循环里画出的。还可以改变[音乐圆环](examples/verification/ring.vela)的音符数量，重新检查时间和间距约束。

```bash
vela export examples/beats.vela
vela locate build/examples/beats.svg --index 3
vela check examples/verification/ring.vela --param N=24
```

### 选择交付格式

每次观察时，所有图形与相机都读取同一个 `time`，单位是秒。在“三次节拍”中，`duration! 2s;` 指定默认播放时长，`circle! $(30+90*time) 50 10;` 让小球每秒向右移动 90 个单位。[夜风铃](examples/modules/main.vela)则让[铃铛摆动](examples/modules/chimes.vela)和[音符播放](examples/modules/music.vela)共用一份乐谱。

- **SVG 动画** 优先使用原生轨道，其余运动在声明时长内自动采样。用 `duration! 4s repeatCount=indefinite;` 让 SVG 循环播放。可定位到任意时刻的场景还可用 HTML 同步播放音频。
- **SVG 与 PNG 快照** 记录指定时刻的画面。`--start 0` 取首帧，也可以指定默认播放范围外的时刻。
- **MP4** 适合程序化运动、相机变化与动态遮挡。原生渲染器逐帧求值，再交由 [FFmpeg](https://ffmpeg.org/) 编码。导出此格式需要在 `PATH` 中提供支持 `libx264` 的 `ffmpeg`。

```bash
vela export examples/pelican.vela -o pelican.svg
vela export examples/pelican.vela --start 2 -o pelican.png
vela export build/examples/beats.vprog -o beats.mp4 --fps 24
```

无法生成可播放的 SVG 时，编译器会说明原因。此时可以指定时刻导出快照或选择视频。详见[动画交付](docs/spec_CN.md#25-动画交付)。如需 [Python 接口](docs/usage_CN.md#python-接口)，运行 `python -m pip install .` 安装同一套编译器。

## 示例与文档

从仓库根目录试试这两个小项目。它们无需下载素材。

- [双立方体信标](examples/beacon/main.vela)将标准库和[自定义元素](examples/beacon/parts.vela)并排展示。右边的立方体在第 0.5 秒亮起光环并发出短音。[导出单帧、WAV 和视频](docs/usage_CN.md#双立方体信标)。
- [问候脚本](examples/greet/main.vela)调用[本地模块](examples/greet/messages.vela)，无需画布。[运行源码或链接后的包](docs/usage_CN.md#脚本)。

[示例目录](examples/)同时提供源码与预览图。[三维示例](examples/3d/)展示了水母、灯塔和行星减速器的建模与运动。

| 示例 | VELA 源码 | SVG 预览 |
| --- | --- | --- |
| 湖心晚照 | [相机投影、倒影与涟漪](examples/west-lake.vela) | [SVG 动画](examples/west-lake.svg) |
| 双峰索道 | [独立运动、动态光照与三维平面贴图](examples/summit.vela) | [SVG 动画](examples/summit.svg) |
| 暮色山行 | [轨道弧长采样与车厢矩阵变换](examples/viaduct.vela) | [SVG 动画](examples/viaduct.svg) |
| 月下鹤灯 | [曲面 UV 贴图、裁剪与遮挡](examples/crane-lantern.vela) | [SVG 动画](examples/crane-lantern.svg) |
| 顺风邮路 | [逆运动学与踏板几何验证](examples/pelican.vela) | [SVG 动画](examples/pelican.svg) |
| 星轨花盘 | [参数化宏与分层旋转](examples/astrolabe.vela) | [SVG 动画](examples/astrolabe.svg) |
| Orbit | [相机环绕与轨道遮挡](examples/orbit.vela) | [SVG 动画](examples/orbit.svg) |
| 仪表盘 | [共享角度与缓动曲线](examples/dial.vela) | [SVG 动画](examples/dial.svg) |
| 三次节拍 | [共用节拍表的动画与声音](examples/beats.vela) | [无声动画](examples/beats.svg) |
| 贝塞尔曲线 | [自适应细分与小球轨迹](examples/curve.vela) | [SVG 动画](examples/curve.svg) |
| 眨眼 | [路径关键帧与裁剪](examples/blink.vela) | [SVG 动画](examples/blink.svg) |
| 星球与卫星 | [路径运动与 `state.pausedAt` 暂停控制](examples/css.vela) | [暂停与继续](examples/css.svg) |
| 沿路径运动 | [弧长、朝向与局部时钟](examples/motion.vela) | [点击变色](examples/motion.svg) |
| 甜甜圈 | [环面网格与隐藏线消除](examples/visibility.vela) | [图形](examples/visibility.svg) |
| 湖光 | [用相同随机种子生成山脊与倒影](examples/reflection.vela) | [图形](examples/reflection.svg) |
| 分形树 | [递归与回调](examples/branches.vela) | [图形](examples/branches.svg) |
| 滤镜与渐变 | [点列数组、前向引用与滤镜合成](examples/filter.vela) | [图形](examples/filter.svg) |
| SVG 与 XHTML | [混合文本与命名空间](examples/text-foreign.vela) | [图形](examples/text-foreign.svg) |

| 文档 | 用途 |
| --- | --- |
| [模型生成指南](docs/model-guide.md) | 可直接提供给模型的英文规则和完整示例 |
| [原生取帧与多版本协作](docs/scene_CN.md) | 时间、状态、相机、视口和区域输入，Python 版本复用与 JSON Lines 协议 |
| [VELA 语言规范](docs/spec_CN.md) | 查阅 SVG 映射、编译期语义、[内置 API](docs/spec_CN.md#7-内置-api) 和 [JavaScript 兼容边界](docs/spec_CN.md#8-javascript-兼容边界) |
| [编译期验证](docs/verification_CN.md) | 参数域、证明范围、反例和[编辑保护](docs/verification_CN.md#检查和编辑保护) |
| [编译器使用说明](docs/usage_CN.md) | 安装、CLI、Python 接口、诊断、调试、导入、优化与[测试](docs/usage_CN.md#测试与复现) |
| [`std:3d`](docs/std-3d_CN.md) | 网格、曲线、曲面、投影与[三维渲染](docs/std-3d_CN.md#三维渲染) |
| [`std:audio`](docs/std-audio_CN.md) | 振荡器、包络、混音、效果器、[WAV 读取](docs/std-audio_CN.md#导入配音)、PCM 和 MDCT |
| [`std:image`](docs/std-image_CN.md) | 将 PNG、JPEG 或 WebP 嵌入 SVG |
