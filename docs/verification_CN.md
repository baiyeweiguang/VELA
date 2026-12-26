# 编译期验证

[English](verification.md) · **简体中文**

[几何示例](../examples/verification/geometry.vela)证明一族圆点始终位于理想轨道上。[音画示例](../examples/verification/ring.vela)检查实际写入 SVG 的运动。线性插值沿弦移动，两端都在圆上，中点仍可能向内偏移。因此要分别验证理想几何与导出误差。

```vela
!vela 0.8;
!params (N: ℕ[3,100]=12, R: ℝ[2,10]=5, F: ℝ[200,2000]=440hz)
where { 0 < F < sampleRate/2; }

const r: ℝ(0,2] = R/(2*N);
svg { circle 0 0 $r; }
!verify { 0 < r < R; }
!verify ideal { N ≥ 10 → r ≤ R/20; }
```

## 输入和标注

入口文件可以在导入之后、创作语句和验证块之前声明一组 `!params (...)`。只有这里的参数接受外部覆盖。默认值和区间端点使用有限数值字面量。省略类型时默认为 ℝ，默认值不决定上下界。`where` 可引用全部输入和编译器的 `sampleRate`，各命题同时成立才算合法。执行用户代码前，编译器依次检查整组默认值和合并全部覆盖值后的组合。输入无效或条件矛盾会停止编译。

| 定义域 | 检查边界上的合法值 |
|---|---|
| ℕ、ℤ | binary64 安全整数，其中 ℕ 含零且非负 |
| ℝ | 有限数值 |
| ℝ²、ℝ³、ℝ⁴ | 恰含二、三或四个有限数值的数组。文件参数仅支持标量 |
| `ℝ(a,b]` | 大于 a 且不超过 b。方括号包含端点，圆括号排除端点。向量各分量分别检查 |

简单的 `const`、`let` 绑定、具名形参和函数返回值都可标注。编译器检查实际发生的初始化、重新赋值、传参和返回，不跟踪通过别名对向量内部的修改。常量标注不能收窄输入范围。证明函数表达式的性质不代表覆盖所有调用和执行路径。

## 数学命题

分号分隔独立命题，比较可以连写。验证块内的 `=` 表示相等，`^` 表示 0 至 32 次整数幂，`%` 对整数和正模数取非负余数。支持 `∧ ∨ ¬ → ↔`、`≠ ≤ ≥`、`π` 和 `‖v‖`。创作代码保留原有的 JavaScript 风格运算规则。

`∀ i,j:Fin(N), i ≠ j → ...` 枚举 0 到 N−1 的全部有序索引对。`∃` 表示存在。多组变量可以连写，如 `∀ i:Fin(N), t ∈ [0,T], ...`。量词应使用新变量名。

| 作用域 | 验证依据 |
|---|---|
| `!verify` | 本次编译结束时入口文件的绑定、输出结构、事件表和选定音轨的混音 |
| `!verify ideal` | 全部合法参数组合上的纯表达式 |
| `!verify artifact` | 标量参考值与读回的 SVG 或双声道 PCM16 WAV。`check` 检查内存产物，导出时检查编码后、写入前的目标文件 |

检查器使用有理数运算。对已观测数值及参数区间端点，使用可往返还原的最短十进制表示。理想模型按数学含义解释源码中的十进制字面量。该模型的证明不保证 binary64 的累积误差、浏览器舍入、扬声器延迟或主观质量。

## 参数族和模块

纯表达式支持局部常量、定长数值向量、索引、具名函数调用、算术、三元表达式和直接返回结果的简单 `if` 分支。检查器枚举小规模有界整数域，用区间包围实数表达式，并化简多项式恒等式。对仿射路径用精确线性消元，保留严格不等式和联合 `where` 条件。候选反例必须在合法输入上重放。即使等式两边写得相同，也会检查除零、负数开方和索引越界。

契约中的 `=`、`+` 和 `-` 对向量逐项比较、相加和相减。普通代码中的 `===` 和 `!==` 比较数组引用，`+` 和 `-` 遵循 JavaScript 的类型转换规则。若证明依赖数组的隐式类型转换、无法确定的引用身份或可能被修改的顶层数组，验证器返回 `unknown`。

旋转规则识别半径和相位相同的余弦、正弦坐标。由正弦的凹性可知，等距分布的不同索引间弦长至少为 4R/N。[递归树](../examples/verification/branches.vela)使用自然数归纳法。对 `f(0)=b`、`f(n+1)=c+a*f(n)`，验证 Q 为正、a 非负、bQ ≤ P 和 cQ+aP ≤ P，即可证明上界 P/Q。该结论只覆盖递推式描述的长度。

库文件可声明 `!verify ideal`，导入或单独检查时在自己的词法作用域内验证。含理想验证块的文件还会自动验证带标注的顶层标量常量，以及形参均为有界标量且返回值有标注的函数，即使当前作品没有调用它。超出枚举或形参数量限制时，报告保留该契约并标记为 `unknown`。参见 [lens.vela](../examples/verification/lib/lens.vela) 和[谐波振幅上界](../examples/verification/lib/timbre.vela)。无界输入需要适用的证明规则，也可以在命题中显式量化有界范围。

## 度量

在 `!verify artifact` 中，`a` 读取源码变量，`@a` 按 ID 读取最终 SVG 对象，动态 ID 写作 `@("b"+i)`。只有 `∀ t ∈ …` 建立隐式时间，单位为秒。内层 `Fin(N)` 索引保留这个时间。圆心写作 `@a.center`，坐标写作 `@a.x` 和 `@a.y`。显式指定的时间优先，例如 `@a(0).center` 和 `@a(T⁻).center`（周期结束前的左极限）。离开时间作用域后，动态观测必须指定时间。固定半径 `@a.r` 无需时间。写成 `@a(t).r` 时仍会校验时间。

对象为圆时，`@a` 表示闭圆盘。相切算相交。`P ∈ @a` 包含边界，`@a ⊆ @sky` 允许内切。对整个周期使用 `[0,T)`，T 必须匹配动画周期。可以在全称量词块开头用 `let` 为独立观测值命名，名称不能与当前或外层量词变量重名。以下片段假定 a 和 b 是周期为 T 的圆。

```text
!verify artifact {
  ∀ t ∈ [0,T) {
    let A = @a.center;
    let B = @b.center;
    ‖A-B‖ > @a.r+@b.r;
    @a ∩ @b = ∅;
  }
}
```

原有写法仍可用，包括 `svg.point`, `radialError`, `centerError`, `separated`, `trajectoryError`, `audio.eventCount`, `event(i)`, `wav.sample(i,c)`。

| 表达式 | 含义 |
|---|---|
| `a.length`、`a[i]` | 入口数组长度和从零编号的数值元素。单次构建最多保留 65,536 个数值用于下标读取 |
| `svg.has(id)`、`svg.count(tag)`、`svg.unresolved`、`svg.duplicateIds` | 指定 ID 是否唯一存在、元素数量、未解析引用数量、重复 ID 数量 |
| `audio.events.length`、`audio.events[k].track`、`.selected`、`.startFrame`、`.endFrame`、`.frames` | 按提交顺序从零编号的事件。结束帧不计入事件 |
| `mix.preClipPeak`、`mix.peakFrame`、`mix.peakChannel`、`mix.clippedFrames`、`mix.frames` | 限幅前绝对峰值、峰值位置、硬限幅帧数和混音总帧数 |
| `wav.frames`、`wav.sampleRate`、`wav.duration`、`wav.channels`、`wav.peak`、`wav[i,c]` | 解码后的帧数、采样率、秒数、声道数、绝对峰值和带符号样本值。PCM16 除以 32768，帧和声道从零编号 |
| `frameError(t,fps)` | t 秒到从零开始的匀速显示时钟最近一帧的秒数 |
| `@arm(t)*[x,y]` | 从最终 SVG 读出 t 秒时局部点在根 SVG 用户空间的位置。用 `[0,0]` 表示局部原点，也可以传入二维向量 P |
| `∀ t ∈ [0,T), \|‖@a.center‖-R\| ≤ px(e)` | 整个周期内，圆心到原点的距离与 R 的最大偏差 |
| `‖@a(t).center-[x,y]‖ ≤ px(e)` | t 秒时圆心距 (x,y) 不超过 e |
| `∀ t ∈ [0,T), dist(@a,@b) > gap` | 整个周期内两个圆盘严格分离，额外间距为非负数 |
| `∀ t ∈ [0,T), ‖@a.center-f(i,t)‖ ≤ px(e)` | 整个周期内圆心与纯函数 `f(i,t)` 的二维坐标之间的最大距离。省略 i 则使用 `f(t)`。最后一个参数为秒数 |

绘制时可在元素内部用 `getLocalMatrix()*[x,y]` 检查到父元素的坐标，用 `getCTM()` 检查累计变换。要验证最终动画，给相关元素命名，再用同一个局部点检查导出的变换链。下例在整个周期内检查两个锚点的距离。

```vela
!vela 0.8;
svg "0 0 100 100" {
  g id=drive transform="translate(50 50)" {
    animateTransform transform rotate from=0 to=360 dur=2s repeatCount=indefinite additive=sum;
    g id=arm transform="translate(25 0)" {circle 0 0 3;}
    g id=pin {circle 25 0 1;}
  }
}
!verify artifact {
  ∀ t ∈ [0,2], ‖@arm*[0,0]-@pin*[25,0]‖ ≤ .01;
  @drive(0) ≈ @drive(2⁻);
  @drive′(0) = @drive′(2⁻);
}
```

`@arm*[x,y]` 只映射坐标，不推断圆心、路径轮廓、可见性或屏幕像素。支持嵌套组中的平移、缩放、旋转、倾斜（`skewX`、`skewY`）和静态 matrix，以及从零时刻无限重复的线性 `animateTransform`（`from/to` 或 `values`，可用严格递增的 `keyTimes` 和 `additive=sum`）。对同一时刻的点间距离，验证器能消去独立分组中等价的平移和旋转，在相邻关键帧间合并运动表达式。无法化简时使用保守区间包围，必要时细分。循环结束前的极限和重置后的值分别检查。反例给出具体时刻。CSS 变换、嵌套视口、`animateMotion` 等超出范围时返回未知。

专用圆盘求解器要求正尺寸的固定视口、默认宽高比、唯一 ID、数值坐标和固定半径。支持圆和祖先分组的静态平移、90° 整数倍旋转和等比缩放。坐标、半径和距离默认使用 SVG 用户单位。圆心误差和圆盘间距的阈值可在比较式任一侧写成 `px(e)`，表示等比缩放后的 CSS 像素。阈值的算术运算写在 `px(…)` 内。圆心可使用从零开始无限重复的线性 `cx` 或 `cy` 关键帧动画。参与比较的运动圆应共享时钟。

每个周期覆盖 `[0,T)`，到达 `T` 时动画回到首帧。检查器逐段精确计算相对位移长度平方的上下界。若两个圆只在 `T` 的左极限相切，`@a ∩ @b = ∅` 仍成立。碰撞报告给出周期内实际发生碰撞的时刻。描边、填色与可见性不属于几何命题。不支持的结构、变换、脚本、缺失的媒体和 HTML 播放器会让相关度量返回未知。

## 端点与区域

把中间关键帧的终点从 `80 20` 改成 `80 21`，可以复现 1 秒时绳尾偏离 1 个单位的反例。验证器在共同时间轴上比较两条轨迹。无关的标题、背景和滤镜定义可以与这些断言共存。全局脚本、样式表、重复 ID 和跨对象动画可能影响查询，无法排除时返回未知。仅设置受支持绘制属性的简单类规则不阻塞几何检查，需要 CSS 层叠的绘制检查仍返回未知。索引上限为 64 MiB 序列化 SVG 和 262,144 个索引元素。仅适用于纯圆场景的优化和基线字段保留原有限制。

```vela
!vela 0.8;
svg "0 0 100 60" {
  rect 2 2 96 56 id=frame fill=none stroke=black stroke-width=2;
  path "M10 20L60 20" id=tow stroke=blue {
    animate d values="M10 20L60 20;M10 20L80 20;M10 20L60 20" dur=2s repeatCount=indefinite;
  }
  g id=boat {
    animateTransform transform translate values="60 20;80 20;60 20" dur=2s repeatCount=indefinite;
    circle 0 0 4;
  }
}
!verify artifact {
  ∀ t ∈ [0,2) {
    @tow.start = [10,20];
    ‖@tow.end - @boat*[0,0]‖ ≤ .01;
    @boat ⊆ @frame;
    @frame.painted ⊆ svg.viewport;
  }
}
```

| 写法 | 含义 |
|---|---|
| `@tow.start`、`@tow.end`、`@tow(2⁻).end` | 直线、折线或单条开放路径在根坐标中的端点。线性循环形变需要命令及相对坐标标志逐项匹配。闭合或多子路径返回未知 |
| `@a`、`@a.painted` | 对象几何或裁剪和遮挡前的填充与描边。组和局部 `use` 实例取子对象并集。开放轮廓表示轨迹，闭合轮廓含内部 |
| `svg.viewport` | 根坐标中的视口矩形。固定尺寸且采用 `xMidYMid meet` 时包含留白。仅有 viewBox 时使用设计矩形。`px(e)` 需要固定尺寸 |
| `P ∈ A`、`P ∉ A`、`A ⊆ B`、`A ⊂ B`、`B ⊇ A`、`B ⊃ A` | 点的归属与集合包含关系。真包含排除相等 |
| `A ∩ B`、`A ∪ B`、`A ∖ B`、`Aᶜ` | 交、并、差、平面补集。视口内的补集写作 `svg.viewport ∖ A` |
| `dist(A,B)` | 点到点、点到图形、非空图形及其并集之间的最小距离。接触时为零 |
| `area(A ∩ B)` | 面积使用根坐标单位的平方。面积为零仍可能共边 |

[骑车的鹈鹕](../tests/fixtures/verification/saltwind.vela)在整个循环内检查围巾是否留在画面中、鸟喙与乘客的帽子是否保持间距、翅膀是否始终接触车把。检查对象是导出的图形，覆盖关键帧之间的运动。

[《再骑一小段》](../tests/fixtures/verification/tandem.vela)中的 `∀ t ∈ [0,loop), @watch.painted ⊆ svg.viewport;` 会计入船长帽的渐变填色与描边。本地静态 `linearGradient` 和 `radialGradient` 可通过本地 `href` 继承色标。所有色标的不透明度均大于零时，渐变覆盖整个图形。全透明渐变不产生绘制区域。部分色标完全透明时，整个图形可作为外界证明没有出画，单凭该外界无法判定接触或越界。动态渐变或无法解析的引用返回 `unknown`。

验证器支持直线、二次和三次贝塞尔曲线（`Q T C S`）、多子路径，以及命令和相对坐标标志一致的线性循环形变。细分控制多边形可估计间距下界，点归属可用非零绕数判定。描边与仿射变换的保守外界可证明包含或间距。仅凭外界重叠无法断定接触。比较同一时刻的距离或接触时，可消去共同的平移和旋转。若一条线性轨迹跟随旋转锚点，可用二阶导数约束相邻关键帧之间的偏差。

一般布尔区域比较要求固定的水平与竖直边界。面积支持圆盘和固定轴对齐多边形组合。含椭圆弧的区域、路径拓扑变化、虚线、动态绘制属性、字体或界限不足可能返回 `unknown`。区间命题的反例须在域内时刻重放。

## 自动视觉巡检

```text
vela check --visual [--manifest <FILE>] [INPUT]
```

安装 `render` 可选依赖和 Chromium 后可直接巡检没有写断言的作品。用 `VELA_PYTHON` 指定解释器。命令启动一次离线浏览器，从首小时内的动画起点、关键帧附近、周期边界和空档选取最多 16 个时刻。检查文字越界和重叠，通过隐藏重绘复查疑似遮挡，并检测突然消失、跳位、闪帧和可能的循环跳变。排版使用报告中的视口尺寸，时序差分使用长边最多 960 像素的预乘颜色和透明度。接近周期结束的采样与 `T⁻` 左极限有区别。

标准错误最多列出三项风险，`--json-errors` 输出 JSON 行。独立的 `visual` 字段记录实际 `times`、请求的 `requested_times`、`coverage`、浏览器版本、截断情况和候选源码。`sampled` 表示已测时刻未发现风险，`risk` 提醒复核，均不改变契约结论。隐藏重绘和命中测试无法唯一归因半透明叠层。契约通过后如缺少渲染环境，巡检报告 `E_RENDER`。普通 `check` 无需浏览器。

指定 `--visual --manifest <FILE>` 后，若未通过的 SVG 断言能定位对象，巡检只选一个相关时刻。`visual.selection` 区分反例、探测点、区间中点和上下文帧。`claim_status` 保留断言结论，`boxes` 与可选的 base64 `crop_png` 定位对象。此时若渲染失败，`visual.status` 为 `unavailable`，原检查仍返回失败。裁片仅写入清单文件，标准错误和 `--manifest -` 均不输出图片。

## 循环接缝

上例用 `@drive(0) ≈ @drive(2⁻)` 比较同一组在开始和重播前的状态。直接取 `@drive(2)` 会读到重置后的首帧。每条动画按自己的时钟计算左极限。若没有元素使用 ID `svg`，可用 `@svg` 指代整个根场景。

| 写法 | 检查范围 |
|---|---|
| `@a(0) ≈ @a(T⁻)` | 对应几何点的最大位移和描边宽度变化分别不超过 0.15，预乘 Alpha 的 RGBA 各分量变化不超过 1/255 |
| `@a(0) = @a(T⁻)` | 相同检查，容差为零。整圈旋转等价 |
| `‖@a(0)-@a(T⁻)‖ ≤ e` | 仅检查对应几何点的位移，包括透明图形，默认用根 SVG 用户单位 |

有固定宽高时，`≈` 的长度单位为 CSS px，否则为根 SVG 用户单位。显式 `px(e)` 要求固定视口。阈值独立于优化参数。报告的 `state_checks` 记录时间、单位和容差。反例的 `witness.comparison` 给出首个已证实的超限位置和差值，差值未必是全局最大值。

检查器读取导出的 SVG，沿祖先变换和子树比较基本图形、同构路径、本地 `use` 和用户空间 `clipPath`。它支持线性属性关键帧，以及从零开始无限重复的线性变换。对二次和三次 Bézier 曲线，控制多边形给出位移上界，必要时细分查找实际超限点。外观比较使用各图形的填充和描边，计入继承属性及透明度，跳过两端都完全透明的图形。它将裁剪边界作为几何约束，不推断遮挡关系或最终合成像素。无法处理的效果、变化的弧线或无法确定的误差界返回 `unknown`。

接缝检查只涉及两个时刻。它不保证中间运动、速度或音频连续。

### 倾斜和虚线

`skewX` 和 `skewY` 可用于静态和线性动画变换。检查器按角度的正切计算坐标和速度。角度为 90° 的奇数倍或待证明区间跨过该点时，结果为 `unknown`。对非等比缩放和倾斜下的描边，检查器对各个方向的宽度变化求保守上界。仅有上界超限时不能断定发生了跳变。

外观比较读取继承或直接设置的 `stroke-dasharray` 和 `stroke-dashoffset`，支持无单位数值和 `px` 的线性关键帧。奇数项列表先复制一遍，重复的实线与间隙对可缩短为基本图案。`none` 或全零表示实线。对于 `≈` 和 `=`，规范化后的图案和周期内的相位必须相同。下例的偏移量变化了 12 个周期，改成 −119 后会报告相位差 1。纯几何和速度命题不比较虚线外观。

```vela
!vela 0.8;
svg "0 0 120 60" width=120 height=60 {
  g id=silk {
    animateTransform transform skewX values="-22;-19;-22" dur=12s repeatCount=indefinite;
    path "M30 10 Q60 55 110 20" fill=none stroke=teal stroke-dasharray="1 9" {
      animate stroke-dashoffset from=0 to=-120 dur=12s repeatCount=indefinite;
    }
  }
}
!verify artifact { @svg(0) ≈ @svg(12⁻); }
```

若某个节点阻碍整组证明，`diagnostic.blocked_element` 标出位置。`diagnostic.local_objects` 最多列出 3 个可另行检查的分支 ID。它们是候选对象，局部命题通过也不会改变整组的 `unknown` 结论。

### 速度连续性

用 `@drive′(0) = @drive′(2⁻)` 要求所有对应几何点在接缝两侧的速度向量一致。允许误差时写 `‖@drive′(0)-@drive′(2⁻)‖ ≤ 5`。裸数表示根 SVG 用户单位每秒，固定视口下 `px(5)` 表示每秒 5 个 CSS 像素。速度没有默认容差，不能用 `≈`。位置和速度应分别检查。例子中的旋转组转完一圈后继续匀速旋转，两项都满足。

`′` 是 U+2032。关键帧时刻 `@a′(t)` 取右侧速度，`@a′(t⁻)` 取左侧速度。检查器对最终 SVG 逐段求导，用坐标增量除以实际段时长，保留旋转圈数，沿祖先变换用乘积法则传播速度。Bézier 曲线对固定路径参数求时间导数。检查范围包括透明几何，颜色、透明度及音频的变化率不在其中。离散动画、非线性缓动及不能确定的误差界返回 `unknown`。

以下往返运动的接缝位置相同，两侧速度分别是每秒 +100 和 −100，速度差为 200。把最后的上限改为 199 即可得到反例。对于符合上述圆心测量条件的圆，可用 `@piston′.center` 检查完整周期的速度上限，检查器逐段验证。

```vela
!vela 0.8;
svg "0 0 120 40" width=120 height=40 {
  circle 10 20 5 id=piston {
    animate cx values="10;110;10" dur=2s repeatCount=indefinite;
  }
}
!verify artifact {
  @piston(0) = @piston(2⁻);
  ∀ t ∈ [0,2), ‖@piston′.center‖ ≤ 100;
  ‖@piston′(0)-@piston′(2⁻)‖ ≤ 200;
}
```

## 连续轨迹和优化

[透视投影示例](../examples/verification/projection.vela)比较编码后的圆心与透视公式的结果。检查器为平滑算术、小整数非负次幂、正弦和余弦计算一阶、二阶导数的区间。若区间长度为 h，加速度范数上界为 M，则用两端误差的较大值加 Mh²/8 约束整段误差。界限不足时继续细分，无法排除奇点或处理分支时返回未知。

在 `-O2` 下，若有适用的 SVG 命题，编译器尝试减少关键帧和小数位数。对函数采样的圆心轨迹，按插值误差选择保留的节点，允许非等距时间。不会重跑回调，也不会改写手写关键帧或指定的 `keyTimes`。先验证原稿，再读回两份 SVG，在两份时间节点的并集上比较位置，利用凸性约束段内位移，最后复核候选的全部相关命题。候选必须体积更小、位移满足 `--visual-error`（默认 0.15 CSS px），且通过原有命题。否则保留原稿，原稿仍需通过验证。`verification.optimization` 记录前后体积、摘要和精确的位移平方上界。

## 检查和编辑保护

```bash
vela check examples/verification/ring.vela --param K=64 --json-errors
vela build examples/verification/projection.vela -O2 --manifest before.json
vela check examples/verification/projection.vela -O2 --baseline before.json
```

第一条命令故意触发反例。半径为 100 时，64 段的最大偏差约为 0.12045 px，71 段和 79 段分别约为 0.09788 和 0.07906 px。构建 release 版 CLI 后可用 `python3 tests/bench_verification.py` 复现对比并测量投影示例的编译耗时。

`verification.claims` 记录方法、源码位置、依赖摘要、证明步数和缓存命中情况。只有已证明的参数族与产物结论可从本地构建缓存复用。实例检查始终重算。指定基线会重新证明，构建时可再加 `--no-cache` 跳过其他增量产物。信任边界包含 Rust 检查器和本地缓存，复核时使用源码和参数重放，无需单独的证明助手。

完整基线保护契约、音频事件表和交付物摘要。若允许部分修改，复制 `verification.baseline`，保留必需的 `version`、`contracts` 和想保护的字段。例如保留 `geometry` 允许配色变化，或只保留 `objects` 中指定的 ID。后两项仅适用于支持的圆形场景，几何摘要忽略圆的填色、描边颜色和透明度。字段不一致或缺失会触发 `E_BASELINE`。

`E_VERIFY` 表示找到反例。遇到不支持的表达式、界限不足或预算耗尽时，开发构建给出 `W_VERIFY_UNKNOWN`，`check`、`build --release` 或指定基线时返回 `E_VERIFY_UNKNOWN`。默认不限制验证步数。指定 `--max-verification-steps` 后，参数校验、实例与参数族证明、优化尝试、交付检查各自计步。参数校验须在执行前通过。数值大小、枚举、路径和细分深度仍有独立限制。Python 使用 `Compiler(source, params={"N": 24}, baseline=manifest, max_verification_steps=2000000).check()`。

SVG 对象检查未通过时，终端尽量只显示相关条件、时刻或区间和对象源码位置。`--json-errors` 保留完整 `claim`，条件块中还会标出未通过的 `condition` 及其来源。只有反例才提供 `witness`。

`unknown` 的 `diagnostic` 记录原因、步数和显式上限。连续检查还可报告未判定的区间、细分深度、变换计算步数和比较界限。`lo` 和 `hi` 是精确有理数，`display` 向外舍入。若有 `diagnostic.sample`，它给出已探测时刻中对该比较最不利的界限，不能据此推断全局极值或断言失败。
