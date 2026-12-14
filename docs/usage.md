# VELA 0.3 编译器使用说明

## 安装与首次编译

编译、检查、导入和格式化只需要 Python 3.10 或更高版本。以下命令从项目根目录运行。运行 `python -m pip install .` 后也可将 `python -m vela` 替换为 `vela`。

将下面的程序保存为 `dots.vela`。有关语法和 SVG 映射，参见[语言规范](spec.md)。

```vela
!vela 0.3;
const points=[[10,20],[30,20],[50,20]];
svg "0 0 60 40" {
  for (const [i,[x,y]] of points.entries()) {
    circle $x $y $(4+i) fill=#197b92;
  }
}
```

```bash
python -m vela check dots.vela --strict-refs
python -m vela compile dots.vela -o dots.svg
```

在浏览器中打开 `dots.svg`，可以看到三个从左到右逐渐变大的圆。

## 选择计算后端

`compile`、`check`、`steps`、`render` 和 `diff` 默认使用 Python 参考解释器。安装 [C++20 扩展](native-3d.md) 后，计算密集的程序可以通过 `--backend cpp` 使用 C++ 虚拟机。指定 `--backend auto` 时优先选择可用的原生扩展。显式选项优先于环境变量 `VELA_BACKEND`。

```bash
python -m pip install ./native
python -m vela compile examples/pelican.vela --backend cpp -o pelican.svg --manifest pelican.json
```

`--backend` 控制表达式与程序执行，`--3d-backend` 单独控制三维投影。复现随机程序时，请对每次编译使用相同的 `--seed`。

## 编译三维图形

0.3 编译器兼容 `!vela 0.2;`。使用[三维空间](spec.md#9-三维空间)时请写 `!vela 0.3;`。默认安装仅需 Python 标准库即可使用全部三维功能。

可选的 C++20 三维内核用于加速三维变换、相机动画、投影和网格消隐。`compile`、`check`、`steps`、`render` 和 `diff` 接受 `--3d-backend auto|python|cpp`。显式参数优先于环境变量 `VELA_3D_BACKEND`。默认的 `auto` 在扩展未安装时使用 Python。强制指定 `cpp` 后，三维场景必须通过原生内核编译。

可以直接在 `!space3d` 中绘制。默认相机从 `(0,0,10)` 看向原点，主点居中，竖直视场角为 60°。修改视角时可单独写 `!camera 4 3 8;`。后续块沿用最近的相机和内参，写 `!camera; !intrinsic;` 可恢复默认配置。

```bash
python -m vela check examples/visibility.vela --strict-refs
python -m vela compile examples/visibility.vela -o visibility.svg
python -m vela compile examples/orbit.vela -o orbit.svg --manifest orbit.json
python -m vela compile examples/orbit.vela --projection-digits 3 -o orbit-small.svg
python -m vela compile examples/west-lake.vela --projection-digits 2 -o west-lake.svg
python -m vela compile examples/summit.vela --projection-digits 2 -O1 -o summit.svg
python -m vela compile examples/crane-lantern.vela --projection-digits 2 -O1 -o crane-lantern.svg
```

[`visibility.vela`](../examples/visibility.vela) 用正交投影绘制甜甜圈形的环面，`mode=hidden` 只保留可见网格线。将它改成 `mode=wireframe` 可以查看全部网格线。[`orbit.svg`](../examples/orbit.svg) 在浏览器中播放预计算的相机环绕动画。复杂模型可以先用较少的面和 `samples` 检查构图，再逐步增加细节。

[月下鹤灯](../examples/crane-lantern.vela) 用 `mesh` 的 `uv` 坐标把鹤纹贴到灯笼曲面上。`clipId=silk` 让灯骨和高光只出现在可见的灯面上。打开[动画](../examples/crane-lantern.svg)，可以看到蝴蝶在第 1.2 秒飞过灯前，第 5.2 秒隐入灯后。

网格边合并、重复点和共线点清理会在消隐后自动执行。线框需要跨转角连接时，可设置 `stroke-linecap=round`。连接处的抗锯齿可能与逐边绘制略有差异。虚线保留各边的起笔位置。

三维圆和椭圆通常可以省略 `segments`。完整轮廓可直接生成 SVG 圆或椭圆，部分可见的描边和动画可生成椭圆弧。需要固定多边形外观时可写 `segments=12`。填充面相互遮挡等情况下的处理见[圆和椭圆的投影](spec.md#圆和椭圆的投影)。

`compile`、`check` 和 `steps` 接受 `--projection-digits N`，范围为 0 至 6，默认 6。Python 接口可用 `compile_svg(source, projection_digits=3)`。它只对输出的三维投影坐标取舍，不降低裁剪和深度计算精度，也不改写普通二维 SVG、描边宽度或作者指定的关键帧时间。消隐后的轮廓可能因舍入而发生变化，自动补充的切换时刻也可能随之改变。低精度可能让极短线段重合或消失。可从 3 位开始比较，在小范围 `viewBox`、精细线条或高倍放大时保留 6 位。

### 检查三维动画

将[标牌样例](spec.md#95-时间轴与三维运动)保存为 `sign.vela`。先用较低的 `samples` 核对位置和光照。要检查某段短暂的遮挡，可在 `!timeline` 或 `!orbit` 中指定 `keyTimes`。例如 4 秒动画中的 `keyTimes=$([0,.48,.5,.52,1])` 会在第 1.92、2、2.08 秒和首尾采样。在 `!timeline` 上指定时，同一时间轴上的二维函数动画也沿用这组时刻。

诊断中的 `frame` 从 0 开始，`keyframe_time` 是该帧在周期中的归一化时间。用 `render --time` 或 `diff --time` 检查画面时传入文档中的实际秒数。

```bash
python -m vela compile sign.vela --strict-svg --strict-refs -O1 -o sign.svg
python -m vela render sign.vela --time 1 -o sign.png
python -m vela diff sign.vela --time 1 3 -o change.png --report change.json
```

即使使用 `-O0`，编译器也会按图元选择插值方式并在遮挡变化附近尝试细化采样。补采样使用已求出的姿态，不会再次执行用户函数。对于两个时刻之间发生的快速转向或短暂交叉，增加 `samples` 或补写 `keyTimes` 后再核对画面。

需要在画布上限定高光范围时，可将图元的[可见区域](spec.md#可见区域与-clipid)导出为裁剪路径。需要图案随表面改变透视时，平面用 `plane`，曲面用[带 UV 的网格](spec.md#98-网格贴图)。减小 `tolerance` 可提高透视贴图精度，同时会增加三角形和输出节点。先检查静态映射，再增加姿态采样密度。

## 压缩 SVG 动画

`compile`、`check`、`steps`、`render` 和 `diff` 可用 `-O` 选择 SVG 输出优化级别。Python 和 C++ 后端共用这一步。要压缩 VELA 源码的 Token 数，见[精确优化](#精确优化)。

```bash
python -m vela compile examples/west-lake.vela --projection-digits 2 -O1 -o lake-compact.svg
python -m vela compile examples/west-lake.vela --projection-digits 2 -O2 --visual-error 0.15 -o lake-smooth.svg --manifest lake.json
```

| 选项 | 适用场景 | 对输出的影响 |
| --- | --- | --- |
| `-O0`（默认） | 需要保留原有 SVG 结构和属性 | 关闭输出优化 |
| `-O1` | 需要保留采样坐标与切帧时刻 | 在绝对、相对、水平和垂直路径命令之间选择短写法，压缩连续重复的关键帧，保留线性动画停顿的两端，合并重复绘制样式 |
| `-O2` | 允许在采样点之间平滑运动 | 在 `-O1` 基础上拟合等间隔连续运动的顶点和锚点。显式时间表、补采样和轮廓切换保留各自的时刻 |

默认只处理 `!space3d` 生成的图元。`--visual-error` 仅用于 `-O2`，取有限正数，默认 0.15。阈值按投影取舍后的原始采样时刻计算，单位是路径所在坐标系的用户单位。它不约束采样之间的画面、变换后的屏幕像素或抗锯齿差异。需要保留离散轨道的切换时刻时选 `-O1`。

加上 `--optimize-2d` 后，编译器也会紧凑编码手写二维折线。支持绝对 `M`、`L`、`Z` 和省略 `L` 的坐标对，最多六位小数。路径可以是静态的，也可以只带一个等间隔、结构一致的线性 `animate d` 动画。曲线、自定 `keyTimes`、叠加动画等跳过这一步。

Python 接口可写 `compile_svg(source, optimization=2, visual_error=0.15, optimize_2d=True)`。`--manifest` 的 `svg_optimization` 记录优化选项、处理的轨道数、拟合轨道数、优化前后的关键帧数、二维路径数和样式节省字节数。全局处理在 `document` 事件前完成，输出以最后一次快照为准。优化过程也计入编译预算。

## 复用静态二维图形

将下面的程序保存为 `tiles.vela`。直接在循环里画 80 个花饰即可，无需给图案命名或手写 `defs`。

```vela
!vela 0.3;
svg "0 0 320 200" {
  for(let i=0;i<80;i++){
    g transform=$(`translate(${16+i%10*32} ${12+Math.floor(i/10)*25})`){
      circle 0 0 11 fill=#183e45;
      path "M-9 0L-3 -3 0 -9 3 -3 9 0 3 3 0 9 -3 3Z" fill=#d39138 stroke=#ffde89;
      circle 0 0 3 fill=#b93924;
    }
  }
}
```

```bash
python -m vela compile tiles.vela -O1 --optimize-2d -o tiles.svg --manifest tiles.json
```

这个例子只需生成一个 `<defs>` 中的图案和 80 个保留原变换的 `<use>`。默认输出为 16,804 字节，开启优化后为 4,039 字节。用 `tiktoken 0.14.0` 的 `o200k_base` 计算含空白的完整源码，上例为 139 Token。将同一图案手写成以下形式为 151 Token。两份源码用上面的选项编译后，输出逐字节相同。

```vela
!vela 0.3;
svg "0 0 320 200" {
  for(let i=0;i<80;i++){
    use #ra transform=$(`translate(${16+i%10*32} ${12+Math.floor(i/10)*25})`);
  }
  defs {
    g id=ra {
      circle 0 0 11 fill=#183e45;
      path "M-9 0L-3 -3 0 -9 3 -3 9 0 3 3 0 9 -3 3Z" fill=#d39138 stroke=#ffde89;
      circle 0 0 3 fill=#b93924;
    }
  }
}
```

- **通用输出**使用 `-O1 --optimize-2d` 或 `-O2 --optimize-2d`。编译器从子节点向上比较元素、属性和子节点顺序，先提取仅外层 `transform` 不同的重复组，再复用具有相同 `d` 的路径。路径的颜色、线宽和变换留在实例上。共用的绘制属性可合并到文档内的 `<style>` 中。
- **Chromium 输出**使用 `-O2 --optimize-2d --svg-target chromium`，对应 Python 参数 `optimization=2, optimize_2d=True, svg_target="chromium"`。编译器还会识别同一条曲线叠绘 2 至 32 层的图案。不同实例可通过 CSS 自定义属性传入路径、线宽、虚线偏移和不透明度。仅在目标支持 CSS `d: path(...)` 和自定义属性时选用，否则这些路径可能不可见。默认目标 `portable` 不生成这种模板。

每轮静态复用都计入新增定义、引用和样式，只有 UTF-8 字节数减少且 gzip（级别 9）体积不增加时才采用。`svg_optimization` 中的 `group_defs`、`path_defs`、`layer_defs` 及对应的 `*_uses` 记录实际新增的定义和实例数。`reuse_bytes_saved` 和 `reuse_gzip_bytes_saved` 从折线编码后开始计算，已包含静态样式复用的收益。

结构复用只处理独立的静态二维 SVG。动画、脚本、事件处理器、已有样式表或类名、外部引用、未解析引用、重复 ID 和陌生命名空间等会阻止结构复用。内联样式仅允许单独设置 `mix-blend-mode` 为 `screen`、`multiply`、`overlay` 或 `soft-light`，且保留带该样式的节点。文档将嵌入带外部 CSS 的网页或程序依赖原有 DOM 时，请用 `-O0`。

## 命令行与诊断

```bash
python -m vela compile examples/pelican.vela -o pelican.svg --manifest pelican.json
python -m vela check examples/filter.vela --strict-refs --strict-svg
python -m vela steps examples/filter.vela --snapshot-dir snapshots
python -m vela import-svg examples/smil.svg --fidelity exact -o smil.vela
python -m vela fmt smil.vela --compact -o compact.vela
```

省略输入时从标准输入读取。`compile`、`import-svg`、`fmt`、`optimize`、`render`、`diff` 省略 `-o` 时写标准输出。文件输出在完整处理成功后原子替换。`check` 成功时不输出图形。默认以警告报告重复 ID 和未解析的本地引用。`--strict-refs` 将它们视为错误。检查范围见[ID 与本地引用](spec.md#32-id-与本地引用)。

`--strict-svg` 在节点提交前检查路径命令及参数、坐标有限性、点对、常用长度、viewBox、变换、SMIL 时长、关键值、时间点、样条和连续插值的路径结构。三维投影结果也接受检查。整文 `!raw-svg` 不支持该选项。静态检查不解析完整 CSS、脚本或全部 SVG 属性语义。`--strict-refs` 独立控制本地引用。普通字符串默认保持透传，使用数组或函数作为动画数据时会自动检查相应节点。

诊断含错误码、文件、行列、片段和可用的调用链及输出节点。`--json-errors` 以 JSON Lines 写入标准错误。位置按 Unicode 码点计算，行列从 1 开始，源码偏移从 0 开始。

| 错误码 | 检查项 |
| --- | --- |
| `E_VERSION`、`E_PARSE`、`E_UNSUPPORTED` | 版本头、文法、未支持的构造 |
| `E_NAME`、`E_UNINITIALIZED`、`E_TYPE` | 绑定、初始化、数据类型 |
| `E_CONTROL_FLOW`、`E_MACRO_CONTEXT` | 跳转范围、宏的调用位置和返回值 |
| `E_SVG_VALUE`、`E_DUP_ATTR` | 插入值和重复属性 |
| `E_SVG_PATH`、`E_SVG_ANIMATION` | 路径数据、动画值及插值约束 |
| `E_TIMELINE` | 时间轴位置、参数及采样方式 |
| `E_RENDER` | 浏览器环境、渲染输入或 DOM 与来源映射不匹配 |
| `E_NAMESPACE`、`E_XML`、`E_REFERENCE` | 前缀、XML 合法性、静态引用 |
| `E_3D` | 空间块位置、镜头参数、索引、面几何、变换及投影错误 |
| `E_BACKEND` | 三维扩展缺失、版本不兼容、加载或执行失败 |
| `E_BUDGET` | 预算耗尽或取消 |

运行错误的 `bindings` 最多列出 12 个可见数值绑定，便于查看循环索引、几何参数等。非有限数用字符串表示。动画错误可含 `attribute`、从 0 开始的 `keyframe`、总数 `keyframe_count` 及回调失败时的归一化时间 `keyframe_time`。路径错误的 `subpath` 和 `segment` 从 1 开始，移动命令也占一段。`coordinate` 是出错分量，`value_offset` 是当前路径字符串内的字符偏移。三维采样的 `frame` 从 0 开始。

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

`diff` 只编译一次，在同一个 SVG 文档的两个时刻截图。适合检查循环接缝、前后景切换和短暂的闪烁。两张图先把 RGB 乘以透明度，再计算每个像素的 R、G、B、A 四个通道中最大的绝对差。严格大于 `--threshold` 的像素以红黄标出，阈值可取 0 至 255，默认 0。指定区域时仅统计和高亮区域内的差异。

使用 `--against frame.png` 时只给一个时间点。参考 PNG 必须与输出宽高一致，逐像素比较时不缩放、不对齐。反查只隐藏当前源文件的图元，保持参考图不变。报告中的 `reference_sha256` 可用来确认对照文件。

- `--width` 和 `--height` 可单独设置，另一边按画布比例计算。默认优先用无单位或 px 宽高，其次用 viewBox 尺寸，最后用 300 × 150。宽高范围为 1 至 8192，总像素数最多 16,777,216。
- `--report file.json` 保存结构化结果。用 `--report -` 写标准输出时须用 `-o` 指定 PNG 文件。省略报告时，反查结果摘要写入标准错误。`--json-errors` 仅在标准错误中输出诊断。
- `--probe N` 最多逐个隐藏 N 个候选图元并重新截图。默认 8，范围 0 至 64。设为 0 可以快速查看差异图。相交区域、笔画和候选框用于筛选，滤镜、蒙版、实例、混合及复合遮挡都可能影响排名。多个图元的贡献可重叠。
- 渲染器在新建的 Chromium 页面中定位 SMIL 和 CSS 动画，禁用文档脚本与外部资源，允许内嵌样式和 data 图片及字体。依赖脚本、外链或用户事件的播放效果需单独验证。使用结构化 VELA 输入，整文 `!raw-svg` 无法反查。浏览器、字体及取整精度可能影响像素比较。

| 报告字段 | 读法 |
| --- | --- |
| `times`、`actual_times` | 请求的秒数及浏览器返回的 SVG 播放时间 |
| `source_sha256`、`svg_sha256`、`seed`、`browser` | 对应的源文件、编译结果、随机种子和 Chromium 版本 |
| `region`、`bbox` | 分析区域和差异包围盒，均为左、上、右、下，右下端点不计入。没有差异时 `bbox` 为 null |
| `changed_pixels`、`max_delta` | 超阈值的像素数和区域内最大通道差 |
| `nodes` | 候选图元的名称、行列、偏移、宏调用链、相关 SMIL 动画及直接引用的定义。CSS 动画附名称和可能关联的样式节点 |
| `overlap_pixels` | 候选包围框覆盖的目标像素数。单帧时目标是选区，双帧时目标是超阈值的像素 |
| `affected_pixels` | 隐藏候选图元后，至少一帧变化超过阈值的目标像素数 |
| `resolved_pixels` | 隐藏后两帧差值回到阈值以内的原差异像素数。该值只衡量此次干预的效果 |

## 随机生成与复现

`Math.random()` 在编译时取样。将下面的程序保存为 `stars.vela`。每颗星的位置和闪烁周期会写入 SVG，浏览器直接播放动画。

```vela
!vela 0.3;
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
python -m vela compile stars.vela -o stars.svg --manifest stars.json
python -m vela compile stars.vela --seed 42 -o stars-42.svg
python -m vela steps stars.vela --seed 42 --snapshot-dir snapshots
```

第一条命令自动选择种子，在 `stars.json` 的 `seed` 字段中记录实际值。若编译在取样后失败，错误诊断会给出种子，`--json-errors` 输出也包含 `seed`。将此值传给 `--seed` 可重现这次编译。后两条命令共用种子 42，便于对照输出和快照。使用相同源码、编译器版本、执行环境及选项复现作品。

`compile`、`check`、`steps` 和 `optimize` 接受 `--seed`，范围为 0 至 9007199254740991 的整数。`optimize` 用同一种子核对原文与紧凑版，保留源码中的随机调用。单独编译优化结果时仍需传入相同的种子。Python 接口 `Compiler`、`compile_svg`、`parse`、`optimize` 接受同名关键字，例如 `compile_svg(source, seed=42)`。

要让源码自行指定随机序列，可在取样前写 `!seed 42;`。这条指令从执行处开始生效，即使传入其他 `--seed` 也会从 42 重新取样。无参数的 `!seed;` 回到初始种子。详见[随机序列](spec.md#54-随机序列)和[湖面倒影示例](../examples/reflection.vela)。

## 分步调试与来源追踪

运行 `python -m vela steps examples/filter.vela --snapshot-dir snapshots` 后，可将标准输出中的事件与 `snapshots/` 下的 SVG 对照。前向引用在相应定义出现前会保留在 `pending` 中。

`steps` 按行输出事件。`syntax` 表示语法检查完成，`computed` 表示一条计算语句完成，`node` 表示节点或批次提交，`reference_pending` 表示出现待解析引用，`document` 表示文档完成。每次事件附当前 `pending` 列表、活动种子 `active_seed` 和该序列已取样的次数 `random_position`。已开始的父元素在调试快照中临时闭合。每次宏调用和直接视觉循环的一次迭代分别作为整体提交。快照不包含失败批次的一部分。空间块内收集几何时立即检查参数。投影完成后，`!space3d` 作为一批节点提交。清单把每个生成节点映射到源图元及宏调用链，`syntax` 记录输入版本。

`compile`、`check`、`steps`、`render` 和 `diff` 可用 `--manifest 文件名` 保存 JSON 清单。

| 字段 | 含义 |
| --- | --- |
| `source_sha256`、`output_sha256`、`output_bytes` | 源码和输出的摘要、输出字节数 |
| `strict_svg` | 是否启用全局 SVG 语义检查 |
| `budget_used` | 累计步数、估算分配字节数、节点计数和最终 SVG 字节数 |
| `syntax`、`backend`、`platform`、`serialization` | 语言版本、计算后端、平台和序列化方式 |
| `vm` | 计算后端的请求值 `requested` 和实际值 `used`。C++ 模式还记录扩展版本、已编译的语句块数和表达式数 |
| `backend3d` | 请求和实际使用的三维后端、构建信息与内核计数。纯二维文件的 `used` 为 `null` |
| `projection_digits` | 三维投影坐标输出的小数位数上限 |
| `limits`、`steps`、`step_version` | 本次限制、执行步数和计数规则版本 |
| `seed`、`random_algorithm`、`random_calls` | 初始种子、算法版本（`splitmix64-v1`）和累计取样次数。未指定种子且没有取样时 `seed` 为 `null` |
| `active_seed`、`random_position` | 结束时的种子及自上次重置以来的取样次数 |
| `origins` | 按前序排列的节点名、源码偏移和调用链 |
| `pending`、`duplicates` | 未解析引用与重复 ID |
| `opaque`、`runtime_checked` | 是否整文直出、是否验证了浏览器运行效果。编译清单中的后者始终为 `false`。浏览器观测数据单独写入 `--report` |

打开来源不明的 SVG 前应检查脚本及外部引用。

## 执行预算

以下参数适用于 `compile`、`check`、`steps`、`render` 和 `diff` 的编译阶段。例如，`python -m vela check dots.vela --max-steps 10000` 会在超出步数预算时报 `E_BUDGET`。

| 参数 | 默认上限 |
| --- | ---: |
| `--max-steps` | 100,000,000 |
| `--max-depth` | 256 次调用，JSON 容器嵌套也以此为上限 |
| `--max-array` | 单个数组、对象、Map、Set 或展开后的调用实参列表 1,000,000 项 |
| `--max-string` | 单个字符串 8,000,000 个 UTF-16 码元 |
| `--max-nodes` | 100,000 个节点 |
| `--max-output` | 33,554,432 字节 |
| `--max-allocation` | 2,147,483,648 字节的累计分配估算 |

超过可配置的上限时，错误的 `budget` 给出指标、触发错误时的计数、上限和对应命令行选项。例如，`{"metric":"nodes","used":101,"limit":100,"option":"--max-nodes"}` 表示第 101 个节点触发限制。计数包括本次未获准的操作，批量操作可一次超过上限多项。优化前的中间输出也受预算限制。取消、宿主栈或系统内存限制不对应某个可调计数器。

清单中的 `step_version` 为 2。语句、表达式、调用、参数绑定、循环、解构、集合遍历、数组展开、排序和批量处理都计入预算。迭代器、回调和宏与主程序共用预算。三维顶点、面、遮挡候选、切分片段、动画采样和输出共用这些预算。分配预算采用解释器内部估算，实际进程内存还包括解析树、Python 运行时和输出缓存。极深嵌套还受 Python 栈限制。超越函数结果可能随平台数学库略有变化。命令行可用 Ctrl+C 中断。

## XML 导入与格式化

从编译后的三维 SVG 导入只能恢复二维投影，重新调整相机需要保留原始 `.vela`。导入器继续使用兼容的 0.2 二维语法。

`import-svg` 保留元素及属性 QName、命名空间声明、属性字符串、所有子节点顺序、混合文本、显式空白、注释、CDATA 和 PI。导入器实际编译并重新解析输出，核对结构。比较忽略属性排列、引号选择、实体写法和空元素写法。XML 声明不作为 PI，XML 换行按解析规则标准化。读取源字节或属性顺序的脚本可能观察到序列化差异。

结构化导入拒绝 DTD。可用[整文形式](spec.md#1-执行模型)保留原文。此模式标记为 `opaque`，跳过结构和引用检查。格式化器按解析器记录的词法单元排版，移除 VELA 源码注释，保留字符串与显式 XML 注释。

## 精确优化

```bash
python -m pip install '.[bench]'
python -m vela bench prepare
python -m vela optimize examples/smil.vela --encoding o200k_base -o small.vela
python -m vela compile small.vela -o small.svg
```

`bench prepare` 下载并校验分词数据，默认放在当前目录 `.cache/vela-tokenizers`。可设置 `VELA_TOKENIZERS` 指向其他目录。之后离线计数。静态输入的优化器尝试复用分号序列、字符串、相同子树和属性集合。每次比较完整源码的 Token 数并重新编译，只采用结构相同且成本降低的候选。算法按顺序搜索，不能保证全局最短。含计算语句的程序只比较原文和紧凑排版，避免重排副作用。

## Python 接口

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

`Compiler`、`compile_svg` 和 `parse` 分别用 `backend` 选择计算后端、`backend3d` 选择三维后端。两个参数都接受 `"python"`、`"cpp"` 和 `"auto"`，省略时遵循上述环境变量和默认值。`Compiler(source, profile3d=True)` 会在清单的 `backend3d.timings` 里记录各阶段的秒数。

安装渲染依赖后，可调用 `from vela.preview import inspect_frames`，再用 `png, report = inspect_frames(vm, output, [0, 0.25], threshold=12)` 获取 PNG 字节和报告字典。`output` 应为同一实例编译出的 SVG 字节。传入单个时间的列表可截取单帧。另传 `reference=Path("frame.png").read_bytes()` 可与参考 PNG 对比。

每次构造一个 `Compiler` 实例。`on_step(event, document)` 在步骤处同步调用，传入当前文档。需要历史快照时请在回调内调用 `serialize(document)` 保存字节。`cancel` 返回真时终止。`Parser(source).parse()` 返回源语法树，`parse(source)` 返回执行后的 XML 树。

## 测试与复现

在仓库根目录运行以下命令，检查语言行为、示例的 SVG 结构和浏览器渲染。词表和渲染记录保存在本机的 `.cache/` 目录中。

```bash
python -m pip install '.[bench,render]'
python -m vela bench prepare
python -m unittest discover -v
python -m tests.render
```

Node.js 用于计算结果对照，包含 `groupBy` 的测试需要 Node.js 22 或更高版本。浏览器测试优先使用系统 Chromium，也可预先运行 `python -m playwright install chromium`。缺少 Node.js 或词表时，相关单元测试标为跳过。渲染测试仅加载已审查的项目样例并拦截外部请求。

### 自定义评测

`bench repr` 读取本地 JSONL 清单，每行描述一个样例。文件路径相对于清单所在目录。比较手写程序时提供 `program`，测量从 SVG 导入的结果时省略它。以下示例将清单和结果放在仓库根目录的 `.cache/` 中。

```bash
echo '{"case_id":"orbit","program":"../examples/orbit.vela","svg":"../examples/orbit.svg"}' > .cache/cases.jsonl
python -m vela bench repr --manifest .cache/cases.jsonl --out .cache/repr.jsonl
```

若需记录逐帧验证结果，运行 `python -m tests.render` 时设置环境变量 `VELA_RENDER_EVIDENCE=.cache/render.json`，再给 `bench repr` 添加 `--render-evidence .cache/render.json`。湖心晚照、双峰索道和月下鹤灯的参考 SVG 使用两位投影精度，在清单中增加 `"projection_digits": 2`。双峰索道和月下鹤灯还需设置 `"optimization": 1` 对应 `-O1`。

`bench generate` 接受本地模型配置和任务清单。任务每行包含 `case_id`、`prompt` 和可选的 `images` 路径数组。配置中的 `rules`、`example`、`spec` 是相对于配置文件的路径，分别指向[模型生成指南](model-guide.md)、自选示例和[完整语言规范](spec.md)。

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
python -m vela bench generate --config .cache/config.json --tasks .cache/tasks.jsonl --out .cache/dry-run.jsonl
```

SVG 与 G0 不含指南，G1 使用模型生成指南，G2 追加示例，G3 只读取完整语言规范。实际发送请求前，需设置模型名、服务地址及配置指定的环境变量，并显式添加 `--live`。两条评测命令编译 VELA 时都使用初始种子 42，模型采样参数单独配置。
