# VELA 语言规范

[English](spec.md) · **简体中文**

[执行模型](#1-执行模型) · [SVG 结构与值](#2-svg-结构与值) · [名称与引用](#3-名称命名空间与引用) · [数据与表达式](#4-数据与表达式) · [绑定与控制流](#5-绑定与控制流) · [函数与宏](#6-函数与宏) · [内置 API](#7-内置-api) · [JavaScript 兼容边界](#8-javascript-兼容边界) · [三维空间](#9-三维空间) · [声音事件](#10-声音事件) · [模块](#11-模块) · [文法摘要](#附录-文法摘要)

## 1 执行模型

VELA 是生成 SVG/XML 和可选音轨的编译期语言。解析器先检查整个文件的语法，包括未执行的分支，再构造语法树。解释器依次执行语句、求值并生成节点和声音事件。序列化器按生成顺序写出 XML，不添加排版空白。生成的 SVG 动画、CSS 和字面脚本留给浏览器执行。音轨与 SVG 分开生成，详见[音画导出](usage_CN.md#音画导出)。

文件使用 UTF-8 和 `.vela` 扩展名。开头可有一个 BOM。标识符和 XML 名称区分大小写。

每个文件的第一条语句是版本声明，例如 `!vela 0.5;`。版本号由两组连续的十进制数字组成，中间用一个点分隔。编译器对所有文件应用当前语言规则，声明的版本号不影响语法、可用功能或执行语义。

```vela
!vela 0.5;
const r=8;
svg "0 0 100 40" {
  circle 20 20 $r fill=#197b92;
  text 40 24 {|VELA|}
}
```

结构化文档展开后恰有一个 SVG 命名空间的 `svg` 根元素。根外可放处理指令、XML 注释和仅含空格、制表符、回车或换行的文本。

另一种文档形式是版本声明后仅有 `!raw-svg "整份文档";`。它要求一个双引号或三双引号字符串，不解析内部结构。

文件顶层、元素的普通子块和宏体是视觉上下文，可以混写计算语句与节点。函数体是计算上下文。分支、循环和内层块继承所在的上下文。只有实际执行到的视觉语句才会产生节点，循环每次迭代和宏每次调用的结果都插入当前位置。

词法单元之间可放空白、`//` 行注释或 `/* … */` 块注释。源码注释不产生 XML 节点。语句按文法显式写分号。函数和宏声明的结束花括号后可附一个分号。

## 2 SVG 结构与值

### 2.1 元素头

`tag key=value;` 表示叶节点，`tag key=value { … }` 表示有子节点的元素，`tag key=value {|…|}` 表示内容为原文的元素（见第 2.3 节）。任意元素和属性均可按 XML 名称书写。在视觉语句起点，关键字、函数调用和赋值等会进入计算语法。给有歧义的 XML 名称加双引号，如 `"function" "class"=item;`。独立的计算表达式可以加括号。

元素名之后可先写位置参数，再按任意顺序写具名属性和属性展开。名称和各字段之间以空白分隔。写出 N 个位置参数时，它们依次对应下表中该元素的前 N 个字段。位置参数可以全部省略。要跳过某个字段，后面的字段就按名称指定。表外元素只支持具名属性和属性展开。

例如，`stop 0 stop-color=#f5fbff;` 把 `0` 赋给 `offset`。`rect 10 20 height=40 width=80;` 先指定 `x` 和 `y`，再按名称给出高和宽。`circle 15 r=4;` 只生成 `cx` 和 `r`。`circle 15 cx=10;` 重复指定了 `cx`，编译器会报错。

| SVG 元素 | 位置字段 |
| --- | --- |
| `svg` | `viewBox` |
| `rect`、`image`、`foreignObject` | `x y width height` |
| `circle` | `cx cy r` |
| `ellipse` | `cx cy rx ry` |
| `line` | `x1 y1 x2 y2` |
| `path` | `d` |
| `polygon`、`polyline` | `points` |
| `text`、`tspan` | `x y` |
| `use`、`mpath`、`textPath` | `href` |
| `stop` | `offset stop-color` |
| `linearGradient` | `x1 y1 x2 y2` |
| `radialGradient` | `cx cy r` |
| `animate`、`set` | `attributeName` |
| `animateTransform` | `attributeName type` |
| `animateMotion` | `path` |

### 2.2 字面量与计算插入

- 裸值仅含 ASCII 字母、数字或 `-+_./:#%@`。`#197b92`、`2.5s`、`http://example.org` 均按原文写入。以注释起始符或 `...` 开头的值须加引号。
- 双引号字符串按 JSON 解码。三双引号字符串保留内部原文，遇到下一组三双引号结束。两者内部的 `$` 均为普通字符。
- `$name` 或 `$(expr)` 占据一个完整值，标记后紧接标识符或左括号。普通字段的结果限字符串或有限数。数组、矩阵和函数的适用字段见第 2.4、2.5 和 9 节。数值转成 JavaScript 十进制文本。`r=1+2` 写入 `1+2`，`r=$(1+2)` 写入 `3`。保留 `.10`、`-0.00`、单位或路径的原始拼写时用字面量。
- `...name` 或 `...(expr)` 将普通对象的自有字段展开为属性。每个键须是合法 QName，每个值遵循插入规则。`undefined` 不表示省略，需先移除该键。

元素头从左到右求值，除第 2.5 节的函数采样外，遇到每项时立即固定属性字符串。随后按第 3 节解析名称并展开位置参数。之后修改变量或对象不影响已经生成的属性。未给出的图形属性保持缺省。

位置参数、显式属性和展开项合计不能产生同名属性。先在对象中覆盖，再把结果展开一次，如 `circle 20 20 8 ...({...pen,stroke:"blue"});`。

### 2.3 文本、转义与特殊节点

文本和属性内容按实际字符书写，序列化器负责 XML 转义。VELA 语句之间的缩进不产生文本节点。用 `!text " ";` 显式写出一个空格。混合内容中的前后空白和各类节点的相对次序都会保留。

**原文块** `{|…|}` 可以替代元素的整个子块，生成一个普通的 `!text` 节点。空原文块 `{||}` 也生成一个空文本节点。块内保留所有空白、引号、反斜杠、注释、花括号和美元符号。VELA 不解析块内内容，也不执行插值。输出时仍按 XML 规则转义，因此块内的 `<circle/>` 是文本。需要计算文本或混排子元素时，在普通子块内使用 `!text $value;`。

遇到第一个完整的 `|}` 即结束原文块，即使它位于字符串或注释中。若正文含有该序列，可用 `{=|…|=}`、`{==|…|==}` 等形式。两端的等号数量须相同，分隔符内部不能插入空白。原文块不嵌套，末尾不加分号。

```vela
!vela 0.5;
svg {
  style {|.label { fill: navy; }|}
  script {=|const marker = "|}";|=}
  text 5 20 "class"=label {
    !text "Hello ";
    tspan font-weight=bold {|VELA|}
    !text "!";
  }
}
```

| 节点 | 规则 |
| --- | --- |
| `!text value;` | 普通文本。根外只允许 XML 空白 |
| `!cdata value;` | CDATA 只能位于元素内，不能含 `]]>` |
| `!comment value;` | XML 注释不能含 `--` 或以 `-` 结尾 |
| `!pi target value;` | 处理指令的目标是静态 XML 名称，不能是任意大小写的 `xml`，数据不能含 `?>` |

结构化内容遵循 XML 1.0 字符范围。CDATA、注释和处理指令的数据不能含回车。`style`、`script` 等元素可用原文块，也可在普通子块内使用 `!text` 或 `!cdata`。输出的 CSS 和 JavaScript 由浏览器解释。

### 2.4 动画与数组

`animate`、`animateTransform`、`animateMotion`、`mpath` 和 `set` 直接生成同名 SVG 元素。字符串按原值写出。SVG 命名空间中还允许以下数组插入，位置参数、具名属性和属性包遵循相同规则。

| 元素 | 字段 | 输入及输出 |
| --- | --- | --- |
| 支持该属性的 SVG 元素 | `viewBox` | 四元数组 `[x,y,width,height]`，宽高非负 |
| 同上 | `stroke-dasharray` | 非负长度列表，如 `[4,2,"1%"]` |
| 同上 | `transform`、`gradientTransform`、`patternTransform` | 六元数组 `[a,b,c,d,e,f]` 或二维仿射矩阵，输出 `matrix(...)` |
| `text`、`tspan` | `x`、`y`、`dx`、`dy`、`rotate` | 逐字长度列表，`rotate` 为角度数值列表。动画中每一帧可传列表 |
| `feColorMatrix` | `values` | `type=matrix` 或省略类型时用 4 行 5 列或 20 个数。`saturate`、`hueRotate` 用一个数。`luminanceToAlpha` 忽略该属性 |
| `feConvolveMatrix` | `order`、`kernelMatrix` | `order` 为宽、高，单值表示正方形，默认 3×3。核矩阵用高×宽的二维数组或等长的一维数组 |
| `polygon`、`polyline` | `points` | `[[0,0],[5,8],[10,0]]` 或 `[0,0,5,8,10,0]` 写为 `0 0 5 8 10 0` |
| `animate`、`animateTransform`、`animateMotion` | `values` | 外层每项为一个关键值，向量分量以空格连接。如 `[[0,10,20],[90,10,20]]` 写为 `0 10 20;90 10 20` |
| 同上 | `keyTimes`、`keySplines` | 时间为一维数组，样条每段有四个控制点坐标。各项或各段以分号连接 |
| `animateMotion` | `keyPoints` | 路径进度的一维数组，长度与 `keyTimes` 相同 |

数组非空。静态列表用空格连接，滤镜矩阵按行展开。数值字段接受有限数或单个数值的字符串，长度还允许单位。动画序列分量为有限数或不含分号的非空字符串。数值使用第 2.2 节的十进制规则。可直接传入颜色和路径的字符串数组。每个数组在其字段求值时固定。普通 SVG 属性不隐式展开任意数组。

`keyTimes` 在 [0,1] 内，从 0 开始且非递减。线性和样条动画有多个时间点时以 1 结束。按时间插值时，关键值数和时间点数相同。`calcMode=spline` 为每一相邻区间提供一组 `keySplines`。在连续插值区间内，路径 `d` 的命令结构和点列 `points` 的点数须分别保持一致。切换不同结构可用 `calcMode=discrete`。相邻关键值的时间相同时直接切换。

### 2.5 时间轴与函数采样

`!timeline` 是用于根 `svg` 内二维内容的视觉块。它创建块作用域，节点按原顺序输出，不生成额外的 XML 元素。声音事件如何使用 `begin` 见[第 10 节](#10-声音事件)。

```vela
!vela 0.5;
svg "0 0 120 60" {
  !timeline dur=3s samples=60 repeatCount=indefinite {
    circle 60 30 6 fill=#197b92 {
      animate cx values=$(t=>60-48*Math.cos(2*Math.PI*t));
      animate cy values=$(t=>30-20*Math.sin(2*Math.PI*t));
      animate r values=$([6,10,6]) keyTimes=$([0,.35,1]);
    }
  }
}
```

- `!timeline $ts` 可直接使用绝对时间标记。数组 `ts` 含 2 至 2049 个非负有限秒数，按非递减顺序排列，末项大于首项。读取该位置参数时固定所有值。首项为 `begin`，首尾之差为 `dur`，各项减去首项再除以时长得到 `keyTimes`。例如 `[1,1.25,1.75,2.25]` 对应 `begin=1 dur=1.25 keyTimes=$([0,.2,.6,1])`。此时不能再指定 `begin`、`dur`、`samples` 或 `keyTimes`。
- 具名字段和展开项在进入块时求值一次。可用 `begin`、`dur`、`end`、`repeatCount`、`repeatDur`、`fill`、`restart` 为块内的 SVG 动画元素及 `set` 提供默认属性。元素显式给出的同名属性优先。时间轴的 `dur` 可用正的 SVG 时长、`media` 或 `indefinite`，`repeatCount` 可用正数或 `indefinite`。省略的属性保持缺省。
- 后代元素、视觉循环及调用的宏使用当前时间轴。内层时间轴独立设置，退出后恢复外层。时间轴也可包围根画布下的 `!space3d`，详见第 9.5 节。它不改变 CSS 或脚本。
- `samples=N` 将一个周期等分为 N 个区间，默认为 48，取 1 至 2048 的整数。采样点为 `t=i/N`，`i` 从 0 到 N，包含两个端点。
- `!timeline keyTimes=$([0,.2,.5,1])` 也可写为 `!timeline keyTimes="0;.2;.5;1"`。时间表有 2 至 2049 项，首尾为 0 和 1，按非递减顺序排列。每项对应周期中的一个采样时刻。同一声明中同时给出的 `samples` 和 `keyTimes` 均须合法，按 `keyTimes` 采样。
- 时间轴的采样设置用于函数形式的 `values`、二维 `transform` 和三维运动。数组和字符串形式的 `values` 保持原样，需要指定时间点时在动画元素上写 `keyTimes`。
- 时间轴内的三种 `animate*` 元素都接受 `values=$(fn)`。元素自身的 `keyTimes` 优先于时间轴，并按第 2.4 节检查。元素头求值完成后，按顺序调用 `fn(t,i)`，`i` 是从 0 开始的采样索引。重复时刻也逐项调用。每次返回一个标量、字符串或向量，立即固定。闭环动画由函数自行保证首尾连续。
- 回调使用普通函数的作用域和执行预算。函数只在编译期运行。函数采样不接受 `calcMode=paced`。`animateMotion` 使用函数且未指定插值模式时写入 `linear`。函数使用 `discrete` 且未指定 `keyTimes` 时写入实际采样时间。

**二维变换采样**

时间轴中的 `transform=$(fn)` 按相同的时钟调用 `fn(t,i)`。返回值可以是 SVG 变换字符串、六元数组或二维仿射矩阵。初始 `transform` 使用首帧矩阵，动画使用标准 SVG `animateTransform` 子节点，排在显式子节点之前。时长默认 8 秒，须为有限时长。各分量共用时间轴的计时属性，首个变换替换基础值，其余按顺序叠加。静态序列只保留基础值。

各帧使用相同的简短变换列表时，可直接插值平移、角度、缩放和错切。矩阵序列按变换分量插值。分解时反三角函数推算的角度取 13 位有效数字，直接写出的角度不受影响。两个矩阵无法区分相差整圈的转角。旋转较快时应增加采样，让相邻帧转角小于 180°。需要明确指定多圈旋转时可直接返回 `rotate(...)` 字符串。SVG 的 `animateTransform` 不接受 `type=matrix`。

## 3 名称、命名空间与引用

### 3.1 XML 名称

元素名和属性名采用 XML QName。带前缀的名称由前缀和局部名组成，两者用一个 `:` 分隔。名称按命名空间 URI 和局部名的组合比较。两个前缀指向同一 URI 时，同局部名的属性仍会冲突。

同一个元素头里的 `xmlns` 声明同时作用于本元素和后代，与声明在头中的位置无关。先绑定所有声明，再解析名称。无前缀普通属性的命名空间为空。只有 SVG 命名空间中的对应元素才能使用位置参数。

根作用域预定义 `xml`。无前缀的 `svg` 根未显式声明默认命名空间时，补入 `xmlns="http://www.w3.org/2000/svg"`。带前缀的根不会自动设置子元素的默认命名空间。前缀必须已绑定，同一元素头不能重复声明同一前缀。`xmlns=""` 清除默认命名空间。带前缀的绑定不能使用空 URI。`xml` 和 `xmlns` 遵守 XML 保留绑定规则。

宏在声明处捕获 XML 作用域，顶层宏的默认命名空间是 SVG。调用处的绑定不同时，展开节点按需补局部声明，保留原前缀。属性包的键在使用它的元素头中解析。

### 3.2 ID 与本地引用

宏展开保留原始 ID。重复生成渐变、裁剪路径或蒙版时，应为每份定义生成不同的 ID，并在引用处使用对应值。

编译器登记 `id` 和 `xml:id`，识别 `href="#id"`、`xlink:href`、常见绘制属性及样式中的 `url(#id)`，以及 SVG `begin`、`end` 中的常见 SMIL 时间引用。尚未见到定义时先记为待解析，定义出现后解除。文档结束时统一报告重复 ID 和未解析引用。形如 `#svgView(viewBox(0,0,50,50))` 的 SVG 视图说明无需同名 ID。静态检查不加载外部资源，也不推算脚本动态构造的引用。

## 4 数据与表达式

### 4.1 基本值

- 数值采用 IEEE 754 binary64。支持十进制、科学计数法、`0x`、`0b`、`0o` 前缀和数字间的单个下划线，如 `0xff_80_00`。`NaN`、`Infinity` 和 `-Infinity` 可以参与计算。`0.1+0.2` 转成字符串为 `"0.30000000000000004"`。
- 计算字符串可用单引号或双引号，支持常见反斜杠转义及 `\xHH`、`\uHHHH`、`\u{码点}`。反引号模板可跨行，用 `${expr}` 插值。字符串的 `length`、下标、切片和匹配位置按 UTF-16 码元计算，越界读取为 `undefined`。迭代按 Unicode 码点进行，因此 `"a😀".length` 为 3，`Array.from("a😀").length` 为 2。
- 布尔值为 `true` 和 `false`。`null` 和 `undefined` 是不同的空值。条件判断中，空值、`false`、正负零、`NaN` 和空字符串为假，其余值为真，包括空数组和空对象。
- 严格相等要求类型相同。对象、数组、集合和函数按引用比较。`NaN` 与自身不相等，正负零相等。`includes`、Map 的键和 Set 的值采用 SameValueZero，额外将两个 `NaN` 视为相同。

### 4.2 数组和对象

数组 `[a,b]` 从零开始，`xs.length` 是项数。只支持密集数组。可覆盖已有项或写入恰好等于长度的下标，越界读取为 `undefined`。数组字面量不允许空位，不能跳跃追加、写负下标、修改 `length`、增加命名字段或用 `delete` 留下空位。`splice` 等原地方法移除项时会移动后续元素。

普通对象包含字符串键的数据字段。`o.name` 和 `o["stroke-width"]` 读写字段，缺失时返回 `undefined`。对象字面量可用标识符、字符串、数值、计算属性名 `[expr]` 和同名字段简写 `{x}`。每项先求键、转成字符串，再求值。后写的同名字段覆盖前值。禁止使用 `__proto__`。

对象枚举时，规范的数组索引键（`0` 至 `4294967294` 的十进制表示，无多余前导零）按数值升序排在最前，其余字符串键按首次插入顺序排列。`Object.keys` 等返回的键都是字符串。

`[...xs,x]` 依次取出可迭代项，`{...base,[key]:value}` 复制自有可枚举字段并覆盖同名键。两种展开都是浅复制，嵌套对象仍共享引用。对象展开忽略空值，数组和字符串按索引键展开。Map 和 Set 的内容须通过迭代读取。

### 4.3 集合与迭代

`new Map(pairs)` 按键存值，`new Set(values)` 按值去重。两者按插入顺序遍历。更新已有键不改变顺序，删除后重新添加会排到末尾。迭代和 `forEach` 跳过尚未访问就被删除的条目，结束前新增的条目仍会被访问。

`for...of`、数组解构、数组展开、实参展开和接受可迭代值的 API 可以消费以下内置值。

| 输入 | 依次产生 |
| --- | --- |
| 数组 | 从下标 0 开始的值，每步读取当前长度和当前项 |
| 字符串 | 各码点对应的字符串 |
| Map | `[key,value]` |
| Set | 去重后的值 |
| 内置迭代器 | 从当前位置开始的剩余项，耗尽后不会重新开始 |

### 4.4 运算与求值顺序

| 从高到低 | 运算 |
| --- | --- |
| 访问、调用、后缀更新 | `.key`、`[expr]`、`(args)`、`?.key`、`?.[expr]`、`?.(args)`、`++`、`--` |
| 前缀 | `typeof`、`!`、`~`、`+`、`-`、`++`、`--` |
| 幂 | `**`，右结合，左侧一元表达式须加括号 |
| 乘除与余数 | `* / %` |
| 加减与字符串连接 | `+ -` |
| 移位 | `<< >> >>>` |
| 关系 | `< <= > >=` |
| 严格相等 | `=== !==` |
| 按位与、异或、或 | `&` 高于 `^`，`^` 高于 `\|` |
| 短路运算 | `&&` 高于 `\|\|`。`??` 与这两者混用时必须加括号 |
| 条件 | `condition ? yes : no` |
| 赋值 | `= += -= *= /= %= **= <<= >>= >>>= &= ^= \|= &&= \|\|= ??=`，右结合 |

位运算把操作数截断到 32 位，移位量只使用低 5 位，`>>>` 作无符号右移。`?.` 遇到 `null` 或 `undefined` 时跳过连续链的剩余部分并返回 `undefined`，包括跳过下标和实参的求值。括号可以结束链。`??` 只在左值为 `null` 或 `undefined` 时求右值，保留 `0`、`false` 和空串。逻辑赋值只在相应运算会求右值时写入目标。

`typeof expr` 返回 `"undefined"`、`"boolean"`、`"number"`、`"string"`、`"function"` 或 `"object"`。`null`、数组、集合、矩阵、路径对象、`Math` 和 `JSON` 属于 `"object"`。对未声明的标识符使用 `typeof` 得到 `"undefined"`。已声明但尚未初始化的绑定仍报 `E_UNINITIALIZED`。成员访问和调用中的错误照常报告。宏不能作为值使用。

一般二元运算从左到右求值。`*` 的左侧为矩阵时，按第 7.8 节进行矩阵乘法，`*=` 同理。普通数组之间的 `*` 仍按数值乘法处理。`+` 在基本值转换后有一边为字符串时拼接，否则做数值加法。两个字符串按 UTF-16 顺序比较，其他关系比较先做数值转换。`&&` 和 `||` 返回决定结果的操作数，条件表达式只求选中分支。前缀更新返回新值，后缀更新返回旧值。

## 5 绑定与控制流

### 5.1 声明与作用域

标识符可用字母、下划线或 `$` 开头，后续可有数字。保留字不能用作绑定名。`let` 和 `const` 可在一条声明中用逗号分隔多个绑定，如 `const x=3,y=x*2,[u,v]=p;`。绑定依次初始化，后项可读取前项。`let x;` 初始化为 `undefined`。`const` 与解构声明需要初始值，`for...of` 的绑定由迭代提供。

每个块建立词法作用域。变量、函数和宏共享名称空间，同一作用域不得重复声明，内层可遮蔽外层。函数声明在进入块时可用。其他声明在执行到初始化之前不可读。`const` 固定绑定，绑定所指向的对象仍可修改。赋值和更新的目标可以是可写绑定、普通对象字段或合法数组下标，不能是可选链。

### 5.2 解构

模式可嵌套，用于声明、形参、`for...of` 和普通赋值。模式中默认值和剩余项的规则见第 6 节。

- `const [x,,z=0,...tail]=p;` 按迭代顺序读取，跳过第二项。`tail` 收集剩余项。模式中的跳过符不产生数组空位。
- `const {x,y:top=0,...style}=o;` 将 `y` 绑定为 `top`，其余未取出的自有可枚举字段复制到 `style`。计算属性名可以写成 `const {[key]:v,...rest}=o;`。空值不能做对象解构。
- `[x,y]=[y,x];` 交换已有变量。以对象模式开头的赋值语句须用括号，如 `({x,y}=point);`。

### 5.3 分支、循环与跳转

条件和循环体使用花括号。`if` 可接 `else if` 和 `else`。`while` 先判断条件，`do { … } while (test);` 先执行一次。普通 `for` 依次执行初始化、条件判断、循环体和更新，省略条件表示恒真。更新部分可用逗号分隔多个表达式，按从左到右执行，如 `for(let i=0,j=n-1;i<j;i++,j--){…}`。`for...of` 只允许一个无初始值的声明模式，每次将下一项绑定到该模式。普通 `for` 的 `let` 循环变量和 `for...of` 绑定按迭代分离，闭包能捕获各次迭代的值。

`switch` 依次用严格相等匹配 `case`。命中后从该处连续执行，直到跳转或块结束。未命中时从可选且唯一的 `default` 开始。所有分支共享一个块作用域。

`break` 退出最近的循环或 `switch`。`continue` 进入最近循环的更新、取下一项或条件判断阶段。两者都不能跨函数或宏。

### 5.4 随机序列

每次编译有一条独立的伪随机序列。变量初始化、函数、宏和回调按执行顺序共享这条序列。只有实际调用 `Math.random()` 才取样。生成的 SVG 保留求值结果，浏览器播放动画时不会重新取样。

- `!seed 42;` 将序列重置到种子 42 的起点。也可以写 `!seed $name;` 或 `!seed $(expr);`，先在当前状态下计算种子，再重置序列。种子必须是 0 至 9007199254740991 之间的整数。
- `!seed;` 回到本次编译的初始种子。若调用方指定了种子，就用该值作为初始种子。否则，在首次取样前执行的第一条带参 `!seed` 确定初始种子。两者均未指定时，首次取样自动选择种子。
- `!seed` 是编译期语句，可在顶层、元素、函数或宏中执行。它不生成 XML 节点。重置后的状态在离开代码块时保留。相同算法和种子产生相同序列，重置不返还执行预算。

下面两行圆点的横坐标和半径逐项相同。每次调用宏都从同一位置开始取样。

```vela
!vela 0.5;
macro row(y) {
  !seed 42;
  for (let i=0;i<8;i++) {
    const x=10+i*20+Math.random()*6,r=2+Math.random()*5;
    circle $x $y $r fill=#197b92;
  }
}
svg "0 0 166 60" { row(15); row(45); }
```

## 6 函数与宏

函数计算并返回数据，可以接收和返回函数。回调遵守同一规则，`forEach` 回调也不能直接输出节点或声音事件。宏在视觉上下文中作为语句调用，原位展开零个或多个节点，也可只生成声音事件。宏可接收计算函数、相互组合和递归，须在声明执行后调用，不能作为值传递。

```vela
!vela 0.5;
const ink={stroke:"#145764","stroke-width":2};
function angle(i,n) { return i*360/n; }
macro ticks(n) {
  for (let i=0;i<n;i++) {
    line 0 90 0 $(i%5===0?78:85) ...ink transform=$(`rotate(${angle(i,n)})`);
  }
}
svg "-100 -100 200 200" { ticks(60); }
```

函数可用声明、函数表达式或箭头函数，如 `function(x){return x*x;}`、`x=>x*x`、`(x,i)=>{return x+i;}`。闭包读取定义环境中绑定的当前值。函数的 `return` 表达式须从同一行开始。无返回值时结果为 `undefined`。宏只能用 `return;` 提前结束。

函数、方法和宏的实参从左到右各求值一次。`f(0,...xs,1,...ys)` 在每个展开项出现时立即取出对应的值。每次调用独立绑定参数。

形参和解构模式从左到右初始化。只有缺失或值为 `undefined` 时才计算默认值，可读取已经初始化的参数。`null`、`false` 和 `0` 均原样保留。`...rest` 将剩余实参或迭代项收集到数组中，在对象模式中收集剩余字段。剩余项必须位于末尾，不能带默认值或尾逗号。

```vela
!vela 0.5;
macro dots({r=3,...attrs}={},...points) {
  for (const [x,y] of points) {
    circle $x $y $r ...attrs;
  }
}
svg "0 0 60 60" {
  dots({fill:"navy"},...[[10,20],[30,40]]);
}
```

## 7 内置 API

调用签名中的方括号标记可选参数，`...` 表示可传多项。方法按接收者类型提供。索引和深度参数先转为数值，有限数向零截断，`NaN` 按 0 处理。切片区间左闭右开，默认从 0 到末尾，负边界从末尾计，超界部分截到合法区间。

### 7.1 数值与转换

常量包括 `Math.PI`、`Math.E`、`Math.SQRT2`（√2）和 `Math.SQRT1_2`（√½）。三角函数使用弧度。数值运算可产生非有限值，插入 SVG 前可用 `Number.isFinite` 检查。

| 调用 | 结果 |
| --- | --- |
| `Math.random()` | 编译时取下一个伪随机数，范围为 [0, 1)。实参会求值，但不设种子。重置序列见[第 5.4 节](#54-随机序列) |
| `sampleRate` | 只读的全局 Number，值为本次编译的音频采样率（Hz），默认 48000，可选 44100 |
| `Math.abs(x)` | 绝对值 |
| `Math.sign(x)` | 正数返回 1，负数返回 −1，保留正负零和 `NaN` |
| `Math.imul(x,y)` | 先转为 32 位整数，乘积的低 32 位按有符号整数返回 |
| `Math.min(...xs)`、`Math.max(...xs)` | 返回全部实参的最小值或最大值。空数组展开后没有实参，分别返回正无穷或负无穷 |
| `Math.floor(x)`、`Math.ceil(x)`、`Math.trunc(x)` | 向下、向上或向零取整 |
| `Math.round(x)` | 最近整数，恰好居中时向正无穷取整，`Math.round(-1.5)` 得到 `-1` |
| `Math.sqrt(x)`、`Math.cbrt(x)`、`Math.pow(x,y)` | 平方根、实数立方根、乘幂 |
| `Math.hypot(...xs)` | 各项平方和的平方根。`Math.hypot(x2-x1,y2-y1)` 计算两点距离 |
| `Math.log(x)`、`Math.log2(x)`、`Math.log10(x)` | 分别以 e、2、10 为底。零的对数为 `-Infinity`，负数的对数为 `NaN` |
| `Math.exp(x)` | 以 e 为底的指数 |
| `Math.sinh(x)`、`Math.cosh(x)`、`Math.tanh(x)` | 双曲正弦、双曲余弦、双曲正切 |
| `Math.sin(x)`、`Math.cos(x)`、`Math.tan(x)` | 三角函数 |
| `Math.asin(x)`、`Math.acos(x)`、`Math.atan(x)`、`Math.atan2(y,x)` | 反三角函数和带象限的角度 |
| `Number([value])`、`String([value])` | 转成数值或字符串。无参数时分别得到 `0` 和 `""` |
| `Number.isFinite(value)` | 仅当参数本身是有限数时为真 |
| `Number.isInteger(value)` | 仅当参数本身为有限整数时为真，不转换字符串或布尔值 |
| `parseInt(s[,radix])`、`Number.parseInt(s[,radix])` | 读取开头的整数。进制范围为 2 至 36，省略或为 0 时按十进制解析，`0x` 前缀选十六进制 |
| `parseFloat(s)`、`Number.parseFloat(s)` | 读取开头的十进制数，可含指数。`parseFloat("3.5px")` 得到 `3.5` |
| `x.toFixed([digits])` | 固定小数位的字符串。位数默认为 0，范围为 0 到 100 |
| `x.toString()`、`x.toString(radix)` | 转换为 2 至 36 进制字符串，默认十进制。10 至 35 用小写 `a` 至 `z` 表示 |

`(255).toString(16)` 得到 `"ff"`，`(-10.625).toString(2)` 得到 `"-1010.101"`。省略进制或传入 `undefined` 时使用十进制。其他进制参数先转为数值并向零截断，结果超出 2 至 36 或不是有限数时报告 `E_TYPE`。整数常量调用方法时可用括号分隔数字和属性访问符。

`parseInt` 和 `parseFloat` 忽略前导空白，读到无效后缀时停止，没有有效前缀则返回 `NaN`。`Number("3px")` 要求完整的数值字符串，结果为 `NaN`。

### 7.2 字符串

| 调用 | 返回值 |
| --- | --- |
| `s.slice([start[,end]])` | 区间内的子串 |
| `s.padStart(n[,pad])`、`s.padEnd(n[,pad])` | 分别在左侧或右侧重复填充至长度 `n`，默认补空格。填充串为空或原串足够长时返回原串 |
| `s.trim()` | 去除首尾的 JavaScript 空白和行终止符 |
| `s.repeat(count)` | 将字符串重复指定次数。次数向零取整后为负数或无穷时报 `E_TYPE` |
| `s.startsWith(search[,start])`、`s.includes(search[,start])` | 从 `start` 处开头匹配或向后查找，返回布尔值。默认从 0 开始 |
| `s.endsWith(search[,end])` | 检查截止到 `end` 的前缀是否以指定子串结尾，默认使用整个字符串。以上三项的位置均截到 0 与字符串长度之间 |
| `s.split([sep[,limit]])` | 按字面分隔符拆分成数组。省略分隔符返回包含原串的一项，空分隔符按码元拆分。`limit` 转为无符号 32 位整数并限制项数，0 得到空数组 |
| `s.replace(search,replacement)` | 替换第一个字面匹配后得到的字符串。可传替换串或回调 `(match,index,source)=>text`。未命中返回原串 |
| `s.replaceAll(search,replacement)` | 按原串从左到右替换全部不重叠的字面匹配。替换规则与 `replace` 相同，空搜索串匹配每个码元边界，包括首尾 |

替换串中的 `$$` 输出美元符，`$&` 插入匹配内容，<code>$&#96;</code> 和 `$'` 分别插入匹配前后的文本。回调的返回值直接作为替换文本。

```vela
!vela 0.5;
const xs=[4,255,128];
const hex=x=>x.toString(16).padStart(2,"0");
const fill="#"+xs.map(hex).join("");
svg "0 0 100 100" {
  circle 50 50 $(Math.max(...xs)/6) fill=$fill;
}
```

圆的半径为 `42.5`，填充色为 `#04ff80`。`padStart` 为小于 16 的通道值补上前导零。

### 7.3 数组的构造、访问和修改

除表中标注的原地操作外，数组方法本身不改写原数组。返回新数组时保留所含对象的引用。

| 调用 | 行为与返回值 |
| --- | --- |
| `Array.from(source[,fn])` | 消费可迭代值，或按类数组对象的 `length` 和数字键读取，缺项取 `undefined`。可选回调 `fn(value,index)` 的结果组成新数组。传入 `null` 或 `undefined` 报错 |
| `Array.isArray(x)` | 仅数组为真。类数组对象和迭代器为假 |
| `xs.at([index])` | 默认返回首项，负下标从末尾计算，越界返回 `undefined` |
| `xs.includes(x[,fromIndex])` | 从指定下标开始按 SameValueZero 查找，返回布尔值。默认从 0 开始，负数从末尾计，早于开头时从 0 开始，达到或超过长度时返回 `false` |
| `xs.slice([start[,end]])` | 浅复制区间，省略参数时复制整组 |
| `xs.concat(...items)` | 浅复制原数组，依次接上每个数组参数的各项，非数组参数作为单项加入 |
| `xs.flat([depth])` | 按原顺序递归展开指定层数的嵌套数组。省略或传 `undefined` 时展开一层，非正深度返回浅副本，`Infinity` 展开所有层，遇到循环引用时报 `E_BUDGET` |
| `xs.join([sep])` | 拼接为字符串，默认分隔符为逗号。`null` 和 `undefined` 作为空串 |
| `xs.push(...items)` | 原地追加各项，返回新长度 |
| `xs.pop()`、`xs.shift()` | 原地移除并返回尾项或首项，空数组返回 `undefined` |
| `xs.unshift(...items)` | 按参数顺序原地插入到开头，返回新长度 |
| `xs.fill(value[,start[,end]])` | 在切片区间内原地填入同一值，返回原数组。填入对象时共享该对象 |
| `xs.splice([start[,deleteCount[,...items]]])` | 从 `start` 开始原地删除指定项数并插入新项，返回删除项组成的数组。无参数时不修改。只传 `start` 时删至末尾。显式传入 `undefined` 或负删除数按 0 处理 |
| `xs.reverse()` | 原地反转顺序，返回原数组 |
| `xs.sort([compare])` | 原地稳定排序，返回原数组。默认按字符串的 UTF-16 顺序排序，`undefined` 排在末尾。比较器 `(a,b)` 返回负数、零、正数分别表示在前、等序、在后，`NaN` 按零处理。数值升序用 `(a,b)=>a-b` |
| `xs.toReversed()`、`xs.toSorted([compare])` | 返回反转或稳定排序后的新数组，规则与 `reverse`、`sort` 相同，保留原数组顺序 |

连接两条边界时，在副本上反转下边界就能保留原始点序。

```vela
!vela 0.5;
const upper=[[4,18],[32,4],[60,12]];
const lower=[[4,28],[32,14],[60,22]];
const boundary=upper.concat(lower.toReversed());
svg "0 0 64 32" {
  polygon $(boundary.map(p=>p.join(",")).join(" ")) fill=#197b92;
}
```

### 7.4 数组回调

下表中 `fn` 接收 `(value,index,array)`，`reducer` 在其前另接收累积值。遍历开始时固定长度，到达每个下标时读取当前值。超出初始长度的新项不会被访问。尚未访问就被移除的下标通常跳过，`find` 和 `findIndex` 仍以 `undefined` 访问，`map` 若因此需要生成空位则报错。

| 调用 | 行为与返回值 |
| --- | --- |
| `xs.map(fn)` | 依次取回调结果组成新数组 |
| `xs.flatMap(fn)` | 每次回调后立即将结果加入新数组，数组结果只展开一层。返回 `[]` 可跳过当前项 |
| `xs.filter(fn)` | 将回调为真的原始项组成新数组 |
| `xs.reduce(reducer[,init])` | 从左到右累积并返回最终值。省略初值时以首项为初值，从第二项开始调用。空数组且未传初值时报错。显式传 `undefined` 算作提供了初值 |
| `xs.forEach(fn)` | 依次调用并忽略回调结果，返回 `undefined` |
| `xs.find(fn)` | 在首个真值处停止，返回该次传入的项。未命中返回 `undefined` |
| `xs.findIndex(fn)` | 在首个真值处停止，返回对应下标。未命中返回 `-1` |
| `xs.some(fn)` | 遇真即返回 `true`，空数组或全部为假时返回 `false` |
| `xs.every(fn)` | 遇假即返回 `false`，空数组或全部为真时返回 `true` |

### 7.5 对象和属性包

| 调用 | 返回值 |
| --- | --- |
| `Object.keys(o)` | 自有可枚举字段的键数组，顺序见第 4 节 |
| `Object.values(o)` | 对应的值数组 |
| `Object.entries(o)` | 对应的 `[key,value]` 数组 |
| `Object.fromEntries(pairs)` | 从可迭代键值对创建普通对象。键转成字符串，后项覆盖同名字段 |
| `Object.groupBy(items,fn)` | 遍历可迭代值，按 `fn(item,index)` 的结果转成字符串分组，返回以分组名为键、组内原始项数组为值的对象 |

前三个方法遇到空值时报错。`Object.fromEntries` 和 `new Map` 以数组或普通对象作为每个键值对，从字段 `0`、`1` 读取键和值，缺失字段取 `undefined`。字符串等基本值不能作为一对。Map 本身可以直接传给 `Object.fromEntries`。

下例过滤未设置的属性，按点阵顺序生成圆。`entries()` 提供的索引用于计算半径。

```vela
!vela 0.5;
const key="stroke-width";
const options={fill:"navy",stroke:undefined,[key]:2};
const attrs=Object.fromEntries(
  Object.entries(options).filter(([,v])=>v!==undefined)
);
const points=[10,30,50].flatMap(x=>[10,30].map(y=>[x,y]));
svg "0 0 60 40" {
  for (const [i,[x,y]] of points.entries()) {
    circle $x $y $(3+i) ...attrs;
  }
}
```

### 7.6 Map、Set 和迭代器

`c` 代表 Map 或 Set，`m` 代表 Map，`s` 代表 Set，`a` 代表数组。遍历次序和修改的可见性见第 4 节。

| 写法 | 行为与返回值 |
| --- | --- |
| `new Map([pairs])`、`new Set([values])` | 从可迭代值创建集合。省略参数或传入空值时创建空集合 |
| `Map.groupBy(items,fn)` | 与 `Object.groupBy` 一样按遍历顺序收集各组的原始项，直接使用回调结果作为 Map 键，按 SameValueZero 比较 |
| `m.get(k)`、`m.set(k,v)` | 读取对应值，缺失时返回 `undefined`。写入或更新后返回原 Map |
| `s.add(v)` | 添加值，返回原 Set |
| `c.size`、`c.has(k)` | 项数、是否包含指定键或值 |
| `c.delete(k)`、`c.clear()` | 删除一项并返回是否成功，或清空集合并返回 `undefined` |
| `c.forEach(fn)` | 依次调用 `fn(value,key,c)`，Set 的键和值相同。返回 `undefined` |
| `a.keys()`、`a.values()`、`a.entries()` | 返回逐项产生数字下标、值或 `[index,value]` 的迭代器 |
| `c.keys()`、`c.values()`、`c.entries()` | 返回逐项产生键、值或 `[key,value]` 的迭代器。Set 的 `entries()` 产生 `[value,value]` |
| `iterator.next()` | 消费一项并返回 `{value,done:false}`，耗尽后返回 `{value:undefined,done:true}` |

```vela
!vela 0.5;
const colors=new Map(Object.entries({sea:"#197b92",sun:"#ffb247"}));
const bands=new Set(["sea","sun","sea"]);
svg "0 0 120 40" {
  let x=0;
  for (const band of bands) {
    rect $x 0 60 40 fill=$(colors.get(band)??"gray");
    x+=60;
  }
}
```

### 7.7 JSON

`JSON.parse(text[,reviver])` 按严格 JSON 语法解析，数值使用 binary64，重复对象键保留最后的值。可选回调 `reviver(key,value)` 按先子项后父项的顺序转换数据。根键为 `""`，数组下标作为字符串传入。返回 `undefined` 可移除对象字段，移除数组项会产生空位，报 `E_UNSUPPORTED`。`__proto__` 键受第 4 节的对象限制。非法 JSON 报 `E_TYPE`。

`JSON.stringify(value[,replacer[,space]])` 按对象枚举顺序生成 JSON 文本。可调用的 `toJSON(key)` 在替换前执行。`replacer` 可为 `(key,value)=>result` 回调，或指定对象字段及顺序的字符串、数字数组。`space` 可为缩进空格数或缩进字符串，最多使用 10 个 UTF-16 码元。回调沿用编译期函数的调用规则，不提供 `this` 或额外的解析上下文。

- 非有限数写成 `null`。函数和 `undefined` 在对象中省略，在数组中写成 `null`，作为根值时返回 `undefined`。
- Map、Set 的条目不会被枚举。需要保留条目时先转成数组，例如 `JSON.stringify([...palette])`。
- 循环引用报 `E_TYPE`。嵌套深度、输出长度和处理量受编译预算限制。

### 7.8 矩阵和坐标系

直接指定变换时，二维用 SVG 变换字符串或六元数组，三维用第 9.3 节的字符串或 16 元数组。需要组合变换、求逆或变换坐标时，用 `matrix(array)` 由同一数组构造不可变矩阵。构造时复制数值，之后修改数组不影响矩阵。

- `matrix([a,b,c,d,e,f])` 表示二维 3×3 矩阵，三行依次为 `[a,c,e]`、`[b,d,f]`、`[0,0,1]`，顺序与 SVG 的 `matrix(a b c d e f)` 一致。
- 16 个数按列组成三维 4×4 矩阵，与 CSS 的 `matrix3d(...)` 顺序一致。平移分量位于下标 12、13、14。

| 表达式 | 结果 |
| --- | --- |
| `A*B` | 同维矩阵的积。对列向量先应用 B，再应用 A |
| `M*[x,y]`、`M*[x,y,z]` | 分别将二维、三维点变换为同长度的新数组。自动补齐 `w=1`，结果除以变换后的 w，w 为零时报错 |
| `M*[x,y,w]`、`M*[x,y,z,w]` | 显式给出齐次分量时返回完整向量，不做除法。仿射变换下用 `w=0` 表示方向，平移不影响方向 |
| `M.T()` | 完整矩阵的转置，保留最后一行 |
| `M.inverse()` | 逆矩阵，矩阵不可逆时报错 |

输入和结果须为有限数。矩阵运算都返回新值。作为变换属性或采样结果时，二维矩阵的最后一行须为 `[0,0,1]`，三维矩阵须满足第 9.3 节的可逆仿射条件。带平移的矩阵转置后可继续计算，不能直接用作仿射变换。

下面先将局部图形旋转 90°，再平移到 `(40,20)`。圆心与线段终点重合。

```vela
!vela 0.5;
const move=matrix([1,0,0,1,40,20]);
const turn=matrix([0,1,-1,0,0,0]);
const pose=move*turn;
const [x,y]=pose*[12,0];
svg "0 0 80 48" {
  line 0 0 12 0 transform=$pose stroke=navy;
  circle $x $y 3 fill=teal;
}
```

画布内可调用 `getLocalMatrix()` 读取当前所在元素自身的变换，`getCTM()` 读取从该元素到画布或三维世界的累计变换。当前元素没有变换时，局部矩阵为单位矩阵。元素头求值期间查询的是父级，进入子块后才包含本元素。宏按调用处所在的层级查询。

- 二维查询只组合沿途的 SVG `transform`，不计算 CSS、视口布局、显式动画子节点或浏览器屏幕坐标。二维贴图内容独立计算。
- 三维查询包含当前空间中的三维变换。要投影局部点，可写 `camera.project(getCTM()*[1,2,3])`。
- 普通语句和声音回调查询首帧。在视觉函数采样中查询当前采样帧，同一时钟的重复时间点按索引区分。二维子回调使用独立时间表时，按归一化时间对父级变换分量插值，重复时刻取最后一项。查询不重新调用父级函数。

### 7.9 路径长度与弧长采样

`new Path2D(d)` 接受 SVG 路径字符串，支持 `M L H V C S Q T A Z`、对应的相对命令和省略的重复命令。构造时固定几何信息，后续查询共用弧长索引。以下两个方法采用 SVG 几何查询的语义，是 VELA 为编译期 Path2D 提供的扩展。

- `p.getTotalLength()` 返回局部坐标中的总长度。闭合边计入长度，移动命令不计入。曲线使用数值积分。不受元素的 `pathLength`、描边或外部变换影响。
- `p.getPointAtLength(s)` 返回沿路径前进 s 个单位处的 `{x,y}`。有限距离限制在零到总长度之间。距离为零时取首个移动点，正距离恰好落在子路径交界时取前一段的终点。空路径长度为零，在空路径上取点会报错。

下面的圆点按弧长等距排列，矩形沿同一条路径运动。

```vela
!vela 0.5;
const d="M10 60 C50 -10 110 110 150 40";
const curve=new Path2D(d), length=curve.getTotalLength();
function pose(t) {
  const {x,y}=curve.getPointAtLength(t*length);
  return [1,0,0,1,x,y];
}
svg $([0,0,160,100]) {
  path $d fill=none stroke=teal stroke-dasharray=$([4,2]);
  for(let i=0;i<=10;i++) {
    circle 0 0 2 fill=teal transform=$(pose(i/10));
  }
  !timeline dur=3s repeatCount=indefinite {
    rect -4 -4 8 8 fill=coral transform=$pose;
  }
}
```

## 8 JavaScript 兼容边界

编译期支持的语法和内置成员以上文为准。下表列出常见差异。写入 SVG 的字面脚本仍使用浏览器提供的 JavaScript 环境。

| JavaScript 写法 | VELA 编译期限制与可用写法 |
| --- | --- |
| `var`、自动插入分号 | 使用 `let`、`const` 和显式分号，如 `const x=10,y=20;` |
| 无花括号的分支或循环、`for...in` | 使用块。遍历对象用 `for (const [k,v] of Object.entries(o)) { … }` |
| `==`、`!=`、`instanceof` | 使用 `===`、`!==`、`Array.isArray`、`Number.isFinite` 等。读取可选配置可用 `theme?.stroke?.width??2` |
| BigInt、稀疏数组、`delete` 运算符 | 数值和数组遵循第 4 节。集合可调用 `delete(k)` |
| 类、`this`、存取器、原型、自定义构造器 | 使用普通对象和闭包。`new` 只允许直接构造内置 Map、Set 和 Path2D |
| `Symbol.iterator`、生成器、自定义迭代协议 | 仅支持第 4 节的内置可迭代值和迭代器，带 `next` 字段的普通对象不可迭代 |
| `thisArg`、将宏用作回调 | 回调通过参数或闭包访问数据。生成节点时在视觉块中使用 `for...of` 调用宏 |
| 正则表达式 | `split`、`replace`、`replaceAll` 按字面字符串匹配 |
| `try/catch`、`throw`、`async/await` | 无对应语法。编译诊断由调用方处理 |
| `Date`、`eval`、浏览器文档树、文件和网络接口 | 无对应编译期内置对象或方法 |

## 9 三维空间

使用 `!space3d` 绘制三维图元。生成基本体、拉伸轮廓、采样曲面或用独立相机投影时，可导入[三维建模标准库](#99-三维建模标准库)。

### 9.1 作用域和继承

`!space3d { … }` 在根 `svg` 的子节点位置生成一批标准 SVG 节点。块内执行编译期语句、循环和宏，先收集世界坐标、面和样式，块结束时统一计算可见部分。同一块的图元彼此遮挡。不同块及其间的二维节点按源码展开顺序叠放，各块互不消隐。空间不能嵌套。普通 SVG 元素保留第 2 节的签名。

```vela
!vela 0.5;
svg "0 0 400 180" {
  !space3d {
    !camera 0 0 8 0 0 0 up="0 1 0" near=0.1 far=100;
    !intrinsic 160 160 100 90;
    line -2 0 0 2 0 0 stroke=teal stroke-width=3;
    line -2 1 2 2 1 2 stroke=coral stroke-width=3;
  }
  line 200 10 200 170 stroke=silver;
  !space3d {
    !intrinsic ortho 20 20 300 90;
    line -2 0 0 2 0 0 stroke=teal stroke-width=3;
    line -2 1 2 2 1 2 stroke=coral stroke-width=3;
  }
  !space3d {
    text 0 -2 0 text-anchor=middle {|Orthographic|}
  }
}
```

- `!camera` 和 `!intrinsic` 均可省略。每项优先取当前块的声明，其次继承上一块的值，首次使用时采用默认值。两条指令的先后不限。
- 省略整条指令表示继承。显式声明时，未写的字段取系统默认值。空指令 `!camera;`、`!intrinsic;` 分别恢复默认相机和默认透视内参。
- 继承依据同一文档的执行顺序，包括宏调用和循环迭代。未执行的分支不影响配置。单独一次编译不读取其他文档的设置。
- `!light` 和 `!orbit` 只作用于当前块。每种配置指令在一个块中最多执行一次，须在第一个图元或三维 `g` 之前。配置指令本身不输出 XML。
- 块内的计算语句遵守第 4 至 7 节。空间几何专用字段还接受数组。每个图元在收集时固定局部坐标、索引、样式和变换轨迹。后续修改数组不影响已收集的几何。

#### 块头配置

`!space3d` 可直接接收具名属性和属性展开。相机、内参、光照和环绕各成一组，同组只能在块头或块内声明一次。不同组可以分开声明。块头不接收位置参数。

| 块头字段 | 等价的块内指令 |
| --- | --- |
| `eye target up near far` | `!camera` 的同名字段 |
| `mode fx fy cx cy` | `!intrinsic` 的同名字段 |
| `light ambient` | `!light direction=… ambient=…`，`light` 为从表面指向光源的向量 |
| `lights` | `!light lights=…;`，使用第 9.4 节的光源数组，与 `light`、`ambient` 互斥 |
| `orbit dur samples keyTimes repeatCount` | `!orbit angle=…` 及其计时字段，`orbit` 为角度。只写计时字段时角度为 0 |

块头表达式在外层作用域按书写顺序各求值一次，随后按环绕、相机、内参、光照的顺序应用各组配置。这样先确定采样时刻，再调用各组的动态字段。同组回调按字段出现的顺序求值。未声明的组沿用原有继承和缺省规则。块内的空指令仍可用于重置继承的相机或内参。

```vela
!vela 0.5;
import {box} from "std:3d";
const view={eye:[4,3,9],target:[0,0,0]};
svg "0 0 320 240" {
  !space3d ...view light="-3 6 4" orbit=360 dur=8s {
    mesh ...(box(3,2,1)) fill=#328bc1;
  }
}
```

### 9.2 坐标系、外参与内参

世界坐标系为右手系，Y 向上。空间数值为绝对值不超过 `1e24` 的有限数，长度不带单位。指令的数值和向量可由 `$name`、`$(expr)` 提供。向量接受数组或以空白、逗号分隔的字符串。

默认相机在 `(0,0,10)`，看向原点，竖直视场角为 60°。设根 `viewBox` 为 `x y W H`，默认主点为 `(x + W/2, y + H/2)`，默认透视焦距为 `fx = fy = H / (2 tan 30°)`。没有 `viewBox` 时以 `(0,0)` 为原点，分别读取无单位或带 px 的宽高。无法确定的宽、高分别按 300、150 计算内参。推定的宽高不写入 SVG，也不作为额外裁剪边界。

```vela
!vela 0.5;
svg "0 0 400 300" {
  !space3d {
    mesh $([[-2,-1,0],[2,-1,0],[0,2,0],[0,0,2]]) $([[0,1,3],[1,2,3],[2,0,3],[0,2,1]])
      fill=#197b92 stroke=white;
  }
}
```

配置指令沿用第 2 节的参数顺序和去重规则。`!camera 4 3 ez=8;` 使用默认观察目标，`!intrinsic ortho 20 cy=90 fy=20;` 使用默认主点横坐标。也可以只写具名字段，如 `!camera ez=6 near=0.1;`、`!intrinsic cx=100;`。`!light` 的三个方向分量都要提供，例如 `!light 1 z=2 y=3;`。

| 指令 | 含义 |
| --- | --- |
| `!camera ex ey ez tx ty tz;` | 相机位置 E 和目标 T。`up="0 1 0"`、`near=0.01`、`far=1e9` 为默认值。要求 E 与 T 不重合，up 非零且不与视线平行，`1e-15 ≤ near < far` |
| `!intrinsic fx fy cx cy;` | 针孔透视投影。`fx fy` 为正焦距，`cx cy` 为主点，均用根画布用户坐标。可在参数前显式写 `perspective` |
| `!intrinsic ortho fx fy cx cy;` | 正交投影。`fx fy` 表示每个世界单位对应的横纵画布单位，均为正。`!intrinsic ortho;` 使用默认透视焦距除以 10 的比例，与默认相机下 Z=0 平面的比例一致。也可用具名属性 `mode=ortho` |
| `!light x y z ambient=0.25;` | 从表面指向光源的非零世界方向。环境光比例取 0 到 1 |
| `!orbit 360 dur=8s samples=48 repeatCount=indefinite;` | 当前相机绕穿过 T 的 up 轴旋转，角度按右手定则。表中为默认值 |

设 `F = normalize(T − E)`，`R = normalize(F × up)`，`U = R × F`。对世界坐标 P，取 `P − E` 在 R、U、F 上的点积为 X、Y、D。D 为朝前的正深度。令透视模式 `k = 1/D`、正交模式 `k = 1`。成像位置为 `u = cx + fx·X·k`、`v = cy − fy·Y·k`，纵向翻转与 SVG 坐标一致。

线与面先在相机坐标中裁剪，再做透视除法。裁剪范围包含近远面和根 `viewBox` 的四个侧面。没有 `viewBox` 时使用明确给出的数值或 px 宽高，两者都无法确定时仅裁剪近远面。结果坐标输出至小数点后最多六位。投影后零长度线段和零面积面不绘制。

### 9.3 几何、变换与样式

三维图元也可混用位置参数、具名属性和属性展开。下表中的位置字段都必须提供，例如 `line 0 0 0 z2=1 y2=2 x2=3;` 或 `mesh $V faces=$F;`。

| 图元 | 位置字段 | 含义 |
| --- | --- | --- |
| `line` | `x1 y1 z1 x2 y2 z2` | 两个端点 |
| `polyline`、`polygon` | `points` | XYZ 三元组数组、扁平数列或坐标字符串。折线可不共面。多边形自动闭合 |
| `mesh` | `vertices faces` | XYZ 点列和从 0 开始的索引面数组，详见第 9.4 节。使用 `uv` 时子块包含二维 SVG，详见第 9.8 节 |
| `rect` | `x y z width height` | 局部 XY 平面上沿正 X、正 Y 延伸的矩形，宽高为正 |
| `plane` | `x y z width height` | 同 `rect` 的不透明矩形，子块包含二维 SVG，详见第 9.7 节 |
| `circle`、`ellipse` | `cx cy cz r`、`cx cy cz rx ry` | 局部 XY 平面中的圆或椭圆，半径为正。默认优先解析投影。显式指定 `segments` 时按等角度取点构成多边形，取值为 3 到 4096 的整数 |
| `point` | `x y z` | 以投影点为圆心的标记。`r` 为正的画布半径，默认 2 |
| `text` | `x y z` | 朝向屏幕的标签，字号使用画布单位。支持原文块，也可在普通子块内使用计算语句和 `!text` |
| `g` | 无 | 组合变换与继承样式。需要子块，不能设置 `id` |

变换可写在组或图元上，例如 `transform="translate(1 2 0) rotateY(35) scale(2)"`。支持 `translate(x y z)`、`rotateX(deg)`、`rotateY(deg)`、`rotateZ(deg)` 和非零 `scale(s)`、`scale(sx sy sz)`。角度为度。先应用最右变换，再向左，子变换先于父变换。投影后不保留三维变换字符串。

三维 `transform` 也接受 16 个数的列主序数组、三维矩阵对象，或在变换列表中使用 `matrix3d(...)`。矩阵须可逆，最后一行须为 `0 0 0 1`。透视由相机与内参决定。三维变换可以包含错切和镜像。

三维 `g` 的样式在收集时按字段传递，子项可覆盖。可用 `fill`、`stroke`、`stroke-width`、`stroke-linejoin`、`stroke-linecap`、`stroke-miterlimit`、`stroke-dasharray`、`stroke-dashoffset`、`stroke-opacity`、`opacity`、`color`、`class`、`vector-effect`、`font-size`、`font-family`、`font-weight`、`font-style`、`text-anchor`、`dominant-baseline`、`letter-spacing`。线和折线默认描边为 `currentColor`。宽度和虚线均在成像平面计量。`id` 只生成一次，标识图元的主输出组。图元同时产生面和描边时，主组包含填充路径，描边独立输出。除空间块外，`plane` 和带 `uv` 的 `mesh` 的子块也能容纳普通 SVG 内容。

#### 圆和椭圆的投影

正交和透视投影均支持解析椭圆。投影使用变换后的中心和两条半轴，包含倾斜平面造成的透视偏移。静态、完整的轮廓可直接输出为 SVG `circle` 或 `ellipse`。引用渐变等绘制资源时，使用路径中的椭圆弧命令 `A`，以保留绘制资源的坐标系。

仅描边的圆和椭圆可与视锥、遮挡面及深度交线求交。编译器按可见角度区间输出椭圆弧。每段可见轮廓单独起笔，裁剪线和遮挡边界不描线。

以下情况使用 64 段多边形作为备用几何。

- 投影退化、穿过相机平面、数值不稳定或短半轴在输出精度下为零。
- 填充面需要裁剪，或其投影包围盒与同一空间内的其他图元相交。绘制和消隐使用同一组顶点。
- 使用虚线、图元 `class` 或根 `svg` 上的 `class`、`style`，需要保留折线的起点和样式。

### 9.4 网格消隐和光照

```vela
!vela 0.5;
const V=[[-1,-1,0],[1,-1,0],[0,1,0],[0,0,2]];
const F=[[0,2,1],[0,1,3],[1,2,3],[2,0,3]];
svg "0 0 300 240" {
  !space3d {
    !camera 4 3 6 0 0 0;
    !intrinsic 360 360 150 120;
    !light 1 3 2 ambient=.35;
    !orbit 360 dur=8s samples=96;
    mesh vertices=$V faces=$F fill=#44bbae stroke=#164052;
  }
}
```

每个面至少含三个互异的有效整数索引，末尾不重复首点。参与遮挡的面需为共面凸多边形。网格整体可以凹陷、开口、带孔或与其他网格相交。单个凹面或非平面四边形须先拆成三角形。

默认描边范围包括所有面的边，也包括三角剖分产生的对角线。`edges` 可显式指定要描的边，每个索引对必须对应 `faces` 中某个面的相邻顶点，首尾也算相邻。共享索引的无向边只描一次。`edges` 不改变面或遮挡关系。例如 `mesh $V $([[0,1,2],[0,2,3]]) edges=$([[0,1],[1,2],[2,3],[3,0]]) stroke=navy;` 只描四周，省去对角线 `[0,2]`。

| `mesh` 模式 | 可见结果 |
| --- | --- |
| `mode=solid`，默认 | 绘制可见填充和显式描边。无贴图时面默认黑色。`fill=none` 时保留遮挡，按消隐线框绘制 |
| `mode=hidden` | 隐去填色，保留遮挡。默认只绘制可见边，`stroke=currentColor` |
| `mode=wireframe` | 忽略该网格的面，仅绘制边。边仍可被同一块的其他遮挡面遮住 |

`rect`、`polygon`、`circle` 和 `ellipse` 设 `fill=none` 时只绘制轮廓，不遮挡其他图元。遮挡面按双面不透明处理，不支持半透明混合。样式表、渐变透明度和后续脚本不参与编译期深度计算。单方向光 `!light` 要求底色为 `#rgb` 或 `#rrggbb`。按变换后的顶点绕序求单位法线 N，光源方向归一化为 L，每个 RGB 分量乘以 `ambient + (1 − ambient)·max(0, N·L)` 后舍入。反向绕序改变亮度，不会剔除该面。

消隐按投影重叠区逐段、逐面计算。透视使用 `1/D`，正交使用 `−D`，数值越大越靠前。两者均可在投影面内线性插值。相交处切分并移除隐藏片段，共面重合区域中后写的面优先。切分产生的辅助边不描线。同一图元的同色填充可合并公共边，贴图三角形保留各自的映射。填充和阴影之后依次绘制隐藏线、可见线、锚点未被遮挡的标记和文字。线条按中心线消隐，文字和标记按锚点整体判断。不同空间块之间仅按二维绘制顺序合成。

#### 轮廓与隐藏线

`contours`、`creaseAngle`、`hiddenStyle` 仅用于 `solid` 或 `hidden` 网格。它们和下文的 `lights`、材质、平面阴影均需 [C++ 三维渲染器](native-3d_CN.md#安装与检查)，无需导入标准库。

`contours` 在可描边范围内取以下类别的并集。接受空白分隔的非空字符串或字符串数组，如 `contours="silhouette crease"`。省略时保留全部候选边。网格贴图允许在接缝两侧复制顶点，分类时位置完全相同的顶点视作同一点，贴图坐标仍各自独立。

| 类别 | 选中的边 |
| --- | --- |
| `border` | 只属于一个面的开放边界 |
| `silhouette` | 开放边界，以及相邻面投影到边的同一侧形成的视轮廓，随视角变化 |
| `crease` | 相邻面之间的折角达到 `creaseAngle` 的棱边。共面且无折角的边不选。阈值默认 30°，范围为 0 至 180 度，仅可与 `crease` 一起指定 |
| `material` | 相邻面 `groups` 索引不同的边。光照造成的色差不产生材质边界 |

指定 `hiddenStyle` 时，额外绘制候选边被遮挡的部分。例如 `hiddenStyle=$({stroke:"#678","stroke-dasharray":[3,2],"stroke-opacity":.4})`。对象字段覆盖原描边样式，可用 `stroke`、`stroke-width`、`stroke-dasharray`、`stroke-dashoffset`、`stroke-opacity`、`stroke-linecap`、`stroke-linejoin`、`opacity`、`class`、`color`、`vector-effect`。启用轮廓或隐藏线时，未指定的 `stroke` 默认为 `currentColor`。

#### 光源、材质与阴影

`lights` 接受光源对象数组，也可用函数逐帧返回整个数组。每个对象必须指定 `type`，可选 `color`（默认 `"#fff"`）和非负 `intensity`（默认 1）。光源和材质颜色使用 `#rgb` 或 `#rrggbb`。

| `type` | 专用字段与效果 |
| --- | --- |
| `"ambient"` | 均匀照亮所有朝向的面 |
| `"directional"` | `direction` 为指向光源的非零世界方向 |
| `"point"` | `position` 为世界坐标。距离为 d 时强度乘以 `max(1,d)` 的 `−decay` 次方。`decay` 非负，默认 0。与面中心重合时跳过该光源 |

有填充的面可指定 `material`。材质可以是颜色字符串或对象。`fill` 默认为图元底色。`specular` 指定高光色，也可用 0 到 1 的白色高光强度，默认 0。`shininess` 是正的高光指数，默认 32。`emissive` 指定自发光色，默认黑色。

逐面按变换后的法线着色，面中心取顶点均值，解析圆和椭圆取圆心。各光源的环境光、漫反射和高光按 RGB 分量累加。受光且朝向相机的面用半角向量 H（指向光源和相机的两个单位向量之和归一化）计算高光，强度因子为 `max(0,N·H)` 的 `shininess` 次方。最后加上自发光并限制到 0 至 255。省略光照时保留底色并加上自发光。显式 `lights=$([])` 时只有自发光。

`mesh` 可用非空数组 `materials` 代替 `material`。单个材质适用于所有面。多个材质按 `groups` 选择，省略 `groups` 时须按面序逐面提供。`groups` 数组与 `faces` 等长，每项是从 0 开始的非负安全整数（最大 2⁵³−1），选择多个材质时不能越界。贴图拆分的三角形继承原面的组号。

`castShadow` 和 `receiveShadow` 接受布尔值，默认均为 `false`。`castShadow=true` 让遮挡面投下阴影。`receiveShadow=true` 的接收面必须是有填充的 `rect`、`polygon`、`plane` 或单面无贴图的 `solid` 网格。有接收面时每个采样时刻都需要方向光或点光源。同一图元不向自身投影。同一接收面上的阴影取并集，裁到接收面的可见区域，用不透明度 0.25 的黑色绘制一次。

```vela
!vela 0.5;
import {box,join,transform} from "std:3d";
const block=box(1.5,2,1);
const shift=[1,0,0,0, 0,1,0,0, 0,0,1,0, 2,0,0,1];
const pair=join([block,transform(block,shift)]);
svg "0 0 320 200" {
  !space3d eye="4 3 8" target="1 0 0"
    lights=$([{type:"ambient",intensity:.3},{type:"directional",direction:[2,3,4]}]) {
    rect -4 -3 -1 10 6 fill=#eff3fa receiveShadow=true;
    mesh ...pair materials=$(["#258ba0",{fill:"#d58b34",specular:.5}])
      contours="silhouette crease" stroke=#263447 castShadow=true;
  }
}
```

#### 可见路径的整理

三维多边形允许连续重复的坐标和重复的闭合点。去重后必须至少剩下三个顶点。索引网格仍遵守面索引的互异要求。

裁剪和消隐完成后，编译器删除同一条可见路径中的连续重复点，以及位于前后两点之间的共线点。折返点和可见区间的端点保留。闭合填充轮廓也检查首尾处的共线点。普通二维 SVG 的路径数据不参与这一步。

同一网格内，只有在原始顶点索引处相接的可见边才可合并。裁剪和遮挡产生的端点不用于连接。实线默认只合并直线上的连续边。指定 `stroke-linecap=round` 且 `stroke-linejoin` 省略或为 `round` 时，允许连接转角并使用圆角接合。虚线、有类名的图元和根 `svg` 带 `class` 或 `style` 的场景保留独立网格边。

#### 可见区域与 clipId

给有填充的 `rect`、`polygon`、`circle`、`ellipse`、`plane` 或 `mode=solid` 的 `mesh` 设置 `clipId`，可将图元消隐后的可见区域导出为 SVG `clipPath`。图元仍照常绘制。`clipId` 的值为不含空白、不带 `#` 前缀的非空 ID，与文档中的其他 ID 共用第 3.2 节的引用规则。

裁剪区域在根画布坐标中随图元和遮挡物的运动更新。它合并各可见面的填充区域，保留孔洞，忽略描边、透明度和贴图内容。完全被遮挡时区域为空。将 `clip-path="url(#...)"` 用于二维内容时，内容保持自身坐标。要让图案贴合曲面，见[网格贴图](#98-网格贴图)。

下例中，立柱左右移动，白色横线上下移动。两者共用一组采样时刻。`clipId=panel` 使白线只出现在立柱没有遮挡的蓝色区域。

```vela
!vela 0.5;
svg "0 0 240 120" {
  !timeline dur=4s keyTimes=$([0,.2,.5,.8,1]) repeatCount=indefinite {
    !space3d {
      !intrinsic ortho 48 48;
      rect -2 -1 0 4 2 fill=#197b92 clipId=panel;
      rect -.2 -1.25 1 .4 2.5 fill=#24364a
        transform=$(t=>"translate("+2*Math.cos(2*Math.PI*t)+" 0 0)");
    }
    rect 0 58 240 4 clip-path="url(#panel)" fill=white {
      animate y values=$(t=>58+24*Math.sin(2*Math.PI*t));
    }
  }
}
```

### 9.5 时间轴与三维运动

`!timeline` 可以同步二维动画和三维场景。下面的标牌随支架摆动，红柱按深度遮住标牌的一部分。标牌内的圆沿二维时间轴移动。

```vela
!vela 0.5;
svg "0 0 320 180" {
  !timeline dur=4s samples=60 repeatCount=indefinite {
    !space3d {
      !camera eye=$(t=>[Math.sin(2*Math.PI*t),1,9]) target="0 0 0";
      !intrinsic 260 260;
      !light direction=$(t=>[2*Math.cos(2*Math.PI*t),1,2]) ambient=.4;
      g transform=$(t=>"rotateY("+35*Math.sin(2*Math.PI*t)+")") {
        rect -.12 -2 0 .24 2 fill=#254562;
        plane -2 -.25 .1 4 2 viewBox="0 0 120 60" fill=#164463 {
          circle 30 30 12 fill=gold {
            animate cx values=$([30,90,30]);
          }
        }
      }
      rect -.25 -2 2 .5 3 fill=#ed594e;
    }
  }
}
```

**时钟与取样**

- 三维函数需要外层 `!timeline` 或已经声明的 `!orbit`。仅包围静态场景不会产生运动。时间轴内的三维动画沿用第 2.5 节的计时属性和采样设置，三维轨道缺省时长为 8 秒，要求有限时长。未设置 `!orbit` 时视角不会自动旋转。
- 单独使用 `!orbit` 时，`angle` 默认 360，可为负。`dur` 默认 8 秒，显式值是带 s 或 ms 的正数。`repeatCount` 默认为 `indefinite`，也可取 1 到 1000000 的整数。有限重复后保留末帧。均匀采样的 `samples` 默认为 48，取 2 到 2048 的整数。也可直接指定第 2.5 节的 `keyTimes`，例如 `!orbit 60 dur=4s keyTimes=$([0,.2,.8,1]);`，对应角度为 0°、12°、48°、60°。
- 两者组合时，`!orbit` 的 `dur`、`repeatCount` 可分别覆盖时间轴默认值。指定 `samples` 或 `keyTimes` 会替换所在空间块继承的采样设置，不影响块外动画。此时 `samples` 允许 1。要改变采样时刻，须在首个三维函数采样之前声明 `!orbit`。每帧先确定当前相机，再按 `angle*t` 环绕当前目标。
- 按源码顺序收集声明，每个动态声明按上述时刻依次用 `(t,i)` 调用该声明的函数字段。同一条指令按字段顺序求值，立即复制返回的向量。回调中的随机数和赋值每次调用都生效。宏、网格拓扑、静态表达式、平面内容仅按普通程序执行一次。后续空间块继承首帧相机和内参。

**可动画字段**

| 声明 | 每次采样的值 |
| --- | --- |
| 三维 `g` 或图元的 `transform` | 第 9.3 节的变换字符串、16 元数组或三维矩阵对象。相对于原始局部坐标，父子按同一时刻组合，同组子项共享父变换 |
| `!camera` | `eye`、`target`、`up` 为三分量向量，也可用独立坐标、`near`、`far`。单个位置向量可给出眼点三分量或眼点和目标六分量 |
| `!intrinsic` | `fx fy cx cy` 为数值，`mode` 为 `ortho` 或 `perspective` |
| `!light` | `direction` 或单个位置向量表示光源方向，也可分别写 `x y z`。`ambient` 为环境光比例。使用 `lights` 时，回调 `(t,i)=>[…]` 返回该时刻的光源数组 |

上述字段都可用常量或函数。向量和对应分量不能重复指定。每帧按变换后的面法线计算光照，反射和非等比缩放会改变法线。所有物体先定位，再在同一空间中重新裁剪、消隐和投影。相机整圈环绕时，独立运动仍按 `t=1` 的结果结束。

**输出与插值**

静止的属性保留单个值，运动属性使用 SVG `animate`。共用动态 `g` 变换的部件在轮廓切换时同步。在同一个 `!space3d` 内，编译器还可以根据三维共边、相对运动、分组、宏实例和描边位置识别相接的部件。识别为同一构件的图元共用采样时刻和切换边界，其他图元可独立插值。分组和宏调用本身不要求所有子图元同步。

可见面、线段和裁剪来源稳定，且投影误差符合要求时，路径可连续插值。可见轮廓改变、弧线扫向反转或无法确认对应关系时，可在局部区间保留上一姿态，直到下一次采样。动画中的解析曲线使用 `A` 命令。`plane` 和带 `uv` 的 `mesh` 随物体或相机运动时，贴图与可见轮廓按给定采样时刻同步切换。

在可能发生遮挡变化的区间，编译器可用已采集的姿态估算中间位置，补充可见性采样。补采样不重新执行函数，不改变 `i`、随机数序列或其他副作用。细化次数有上限，复杂场景可能只使用原采样点，短暂的交错也可能漏检。需要精确控制的时刻应显式写入 `keyTimes`。

### 9.6 编译期投影查询

在根 `svg` 内容中，`camera.project(P, angle=0)` 将世界坐标 P 投影到根画布的用户坐标系。P 采用第 9.2 节的三维向量格式。可选角度以度计，沿 `!orbit` 的方向相对当前相机环绕。查询不修改相机，也不输出节点。

在 `!space3d` 内，查询使用已配置的相机和内参。在三维采样函数中调用时使用当前采样时刻已生效的配置，包含此前声明的环绕角，显式 `angle` 在此基础上叠加。配置函数求值期间，其自身尚未生效。非采样语句使用首帧。块外使用最近完成的空间块配置。首次配置前使用默认值。查询不套用三维组的局部变换或外层 SVG 变换。

- 深度 D 小于近裁剪距离或大于远裁剪距离时返回 `null`。两个边界上的点可投影。
- 其余点返回 `[u,v,sx,depth,sy,inView]`。`depth` 为 D，`sx=fx·k`、`sy=fy·k` 为相机横、纵方向的投影比例。返回值保留计算精度。
- 超出画布侧面时仍返回投影坐标，`inView` 为 `false`。该布尔值只检查视锥，不能判断点是否被网格遮挡。

下面在二维画布上绘制一个跟随相机运动的标记。该点始终在近远面之间。

```vela
!vela 0.5;
svg "0 0 240 160" {
  !space3d { !camera 0 4 8; !intrinsic 240 240; }
  const track=t=>camera.project([2,0,0],360*t);
  !timeline dur=6s samples=72 repeatCount=indefinite {
    g {
      animateTransform transform translate values=$(t=>track(t).slice(0,2));
      circle 0 0 6 fill=coral { animate r values=$(t=>.22*track(t)[2]); }
    }
  }
}
```

### 9.7 平面上的二维 SVG

`plane x y z width height viewBox="u v w h" tolerance=.75 { … }` 在局部 XY 平面放置一块双面不透明的矩形。`(x,y,z)` 为左下角，`width` 和 `height` 为正的世界长度。`viewBox` 默认为 `0 0 width height`，左上角映射到 `(x,y+height,z)`。内容向右、向下延伸，两轴分别缩放至铺满矩形。背面看到镜像。

子块使用普通二维 SVG 语法，支持宏、引用和动画，不能嵌套三维空间。定义在文档中只生成一次，ID 与整份文档共享。请避开内部 ID 前缀 `__vela_plane_`。图案通过 `use` 引用，依赖原始 DOM 层级的选择器和事件目标可能变化。

底板默认白色，不接受 `fill=none`。方向光只改变底板，图案保持原有配色。图案透明处露出底板。整个矩形参与深度测试，图案和底板共用可见边界，投影后超出边界的内容被裁掉。

正交投影或等深平面使用一个仿射变换。倾斜透视面使用分片仿射近似。`tolerance` 是正数，按根画布单位控制片内几何映射误差，默认 0.75。该参数不约束浏览器抗锯齿和片边混合。更小的值会增加三角形数量和 SVG 体积。

### 9.8 网格贴图

`mesh $V $F uv=$UV { … }` 把二维 SVG 贴到网格表面。`uv` 和二维子块须同时提供。贴图只支持 `mode=solid`，底色默认为白色，不接受 `fill=none`。子块、方向光、可见区域和 `tolerance` 的规则同第 9.7 节。

- `uv` 按顶点顺序给出坐标对，可用 `[[u,v],…]`、扁平数组或坐标字符串。每个顶点恰好对应一对坐标，两个分量都在 [0,1] 内。若同一空间位置在接缝两侧需要不同的 UV 坐标，可重复该顶点并分别索引。
- 贴图的 `viewBox` 默认为 `0 0 1 1`。给定 `viewBox="x y w h"` 时，`[u,v]` 对应图案中的 `(x+u*w, y+v*h)`。`[0,0]` 为左上角，`[1,1]` 为右下角。
- 每个面从首顶点开始按索引顺序拆成扇形三角形，内部新增的对角线不描边。允许镜像映射，UV 三角形不能退化。每个三角形上的图案只显示在该三角形的可见部分。

下面的网格在中间向前折起。两个面共用一幅图案，纹样沿折线延续。

```vela
!vela 0.5;
const V=[[-2,1,0],[0,1,1],[2,1,0],[-2,-1,0],[0,-1,1],[2,-1,0]];
const F=[[0,3,4,1],[1,4,5,2]];
const UV=[[0,0],[.5,0],[1,0],[0,1],[.5,1],[1,1]];
svg "0 0 240 140" {
  !space3d {
    !intrinsic 480 480;
    mesh $V $F uv=$UV viewBox="0 0 200 100" {
      rect 0 0 200 100 fill=#244363;
      circle 100 50 32 fill=#ffc46b;
      line 0 72 200 72 stroke=white stroke-width=4;
    }
  }
}
```

### 9.9 三维建模标准库

通过[具名导入](#111-导入和导出)使用 `std:3d`。该模块需要 [C++ 三维扩展](native-3d_CN.md#安装与检查)。直接在 `!space3d` 中绘制图元和调用 `camera.project` 均无需导入该模块。

建模函数在编译期生成几何对象。将对象展开到 `!space3d` 的 `mesh` 上即可绘制。重复使用同一对象时，可以分别指定样式和变换。

```vela
!vela 0.5;
import {lathe, box} from "std:3d";

const post=lathe([[0,-1],[.32,-1],[.32,-.8],[.2,-.7],[.2,1],[0,1]],16);
svg "0 0 320 200" {
  !space3d eye="3 2 7" light="-2 5 4" {
    for(const x of [-2,0,2]) {
      mesh ...post transform=$(`translate(${x} 0 0)`) fill=#a54532;
    }
    mesh ...(box(5,.3,1)) transform="translate(0 1.15 0)" fill=#dbad68;
  }
}
```

几何对象含非空的 `vertices`（XYZ 三元组数组）和 `faces`（索引数组的数组）。可选的 `edges`、`groups` 和 `uv` 分别记录描边范围、逐面分组和逐顶点纹理坐标。将几何对象整体展开可保留这些字段。含 `uv` 时还须提供第 9.8 节的二维子块。输入坐标和向量使用数值数组，各分量为绝对值不超过 `1e24` 的有限数。长度和基本体的半径为正。分段数为整数，上限为 4096，除另有说明外至少为 3。

#### 基本体

下表的基本体以原点为中心，面从外侧看按逆时针排列。等号后为省略参数时采用的默认值。

| 函数 | 几何 |
| --- | --- |
| `box(w=1,h=w,d=w)` | 沿 X、Y、Z 轴的宽、高、深。`box(2)` 为边长 2 的立方体 |
| `sphere(r=1,n=24,m=12)` | 半径 `r`，绕 Y 轴分 `n` 段，从南极到北极分 `m` 段，`m≥2` |
| `cylinder(r=1,h=1,n=24)` | 沿 Y 轴的圆柱，半径 `r`，高 `h`，圆周分 `n` 段，两端封闭 |
| `cone(r=1,h=1,n=24)` | 底面半径 `r`，高 `h`，圆周分 `n` 段，底面封闭，锥尖在 Y 轴正向 |
| `torus(R=1,r=.25,n=36,m=16)` | 主环在 XZ 平面，主半径 `R` 大于管半径 `r`。沿主环分 `n` 段，管截面分 `m` 段 |
| `icosahedron(edge=2)` | 边长为 `edge` 的正二十面体 |

#### 三维曲线

`bezier(points)` 用 3 或 4 个 XYZ 控制点构造二次或三次贝塞尔曲线。`catmullRom(points,closed=false)` 用至少两个 XYZ 点构造经过各点的向心 Catmull–Rom 样条，相邻点不能重合。`closed` 为布尔值，闭合时可在末尾重复首点，去掉该重复点后至少保留三个点。

曲线对象不可变，在构造时复制控制点，长度须为正。以下 `u` 均为 [0,1] 内的弧长比例，弧长通过数值积分近似。闭合曲线的 `u=1` 和 `u=0` 取相同的点、切线和坐标系。

| 方法 | 返回值 |
| --- | --- |
| `c.getLength()` | 曲线总长 |
| `c.getPointAt(u)`、`c.getTangentAt(u)` | XYZ 位置或单位切向量 |
| `c.getFrameAt(u)` | 三维矩阵，局部原点在曲线上，正 Z 轴沿切线，X、Y 轴沿曲线平行移动，闭合时校正接缝扭转 |
| `c.getSpacedPoints(n)` | 按弧长等分为 n 段的 `n+1` 个点，含首尾，`n` 为 1 至 4096 的整数 |

```vela
!vela 0.5;
import {bezier,box} from "std:3d";
const rail=bezier([[-3,-1,0],[0,3,1],[3,-1,0]]);
svg "0 0 320 180" {
  !space3d dur=3s samples=24 light="-1 2 3" {
    polyline $(rail.getSpacedPoints(48)) stroke=#627890;
    mesh ...(box(.4,.4,.8)) transform=$(t=>rail.getFrameAt(t)) fill=#df8732;
  }
}
```

#### 截面与曲面

- `extrude(profile,depth)` 从 `z=0` 拉伸到 `z=depth`，生成两个端盖和侧面。`profile` 可以是一个 `[x,y]` 点列或多个这样的点列，每环至少三个不同点，Y 向上，自动闭合，允许末尾重复首点。也可传入 SVG 路径字符串或 `Path2D`，每条子路径都须用 `Z` 或 `z` 闭合。转换路径时 Y 取反，每段贝塞尔曲线或非退化圆弧按参数等分为 16 段折线。支持凹轮廓，多环按奇偶规则形成孔洞。轮廓不能自交、相交、相切或折返重叠。
- `lathe(profile,n=32)` 将至少两个 `[r,y]` 点构成的折线绕 Y 轴旋转一周。每一圈从 `[r,y,0]` 向 Z 正向取样。半径 `r` 非负，相邻点不能重合或都在轴上。端点半径为零时收拢到轴上，非零时端口敞开。末尾重复首点则闭合截面，闭合截面至少三个不同点。
- `loft(rings)` 依次连接至少两个 XYZ 截面环的对应顶点，不封端盖。各环点数相同且至少为 3，首点和绕序应相互对应，每环自动闭合，不重复首点。
- `sweep(radius,path,n=16)` 沿 XYZ 折线扫出半径为 `radius` 的圆管，`n` 为圆周分段数。`sweep(profile,path)` 改用面积非零的二维截面，至少三个点，自动闭合。截面垂直于路径切线，沿路径按平行移动确定朝向。路径至少两个点，相邻点不能重合，不能原路折返。开放路径不封端盖。末尾重复首点时路径闭合，至少三个不同点。两种写法的 `path` 都可直接传曲线对象，等价于传 `path.getSpacedPoints(64)`。
- `surface(fn,nu,nv,options={})` 在单位正方形上取样。依次令 `v=j/nv`，每行从左至右令 `u=i/nu`，调用 `fn(u,v)` 并复制其返回的 `[x,y,z]`。正面朝向为 u 方向与 v 方向的叉积。两个方向默认各至少 1 段，采样包含 0 和 1。布尔选项 `closedU`、`closedV` 默认为 `false`。闭合方向至少 3 段，跳过参数 1，将最后一列或行连回首列或首行。

`loft`、`sweep`、`surface` 生成网格时会拆分非平面或凹的四边形，内部对角线不参与描边。避免相邻采样点重合或网格单元退化。

#### 几何变换、合并与贴图

以下函数均返回独立的新几何对象，保留输入的面顺序，不修改原数组。

- `transform(geometry,matrix)` 将第 9.3 节的三维仿射矩阵对象或列主序 16 元数组作用到顶点。索引、`edges`、`groups` 和 `uv` 保持不变。镜像会反转面朝向。
- `join(geometries)` 按非空数组的顺序拼接几何体，给顶点索引加上前面各几何体的顶点总数，不焊接重合点。每个输入内的组按首次出现顺序分配新的连续组号，从 0 开始，不同输入不共用组号。未分组的输入各占一组。只要一个输入指定 `edges`，其余未指定的输入就按默认描边范围补全边。各输入须全部提供或全部省略 `uv`。
- `uv(geometry,mode="auto")` 生成或替换逐顶点的 `[u,v]`。`"box"` 沿各面的主法线轴平面投影，`"cylinder"` 和 `"sphere"` 分别使用绕 Y 轴的柱面和球面展开。`"auto"` 识别围绕 Y 轴均匀分段的旋转体，包括球体和圆环，其余使用 `"box"`。接缝和极点按需复制顶点，重映射面和描边索引，保留每条原始边的描边范围。展开退化时改用平面投影，仍退化则报错。可直接写 `mesh ...(uv(box(2))) { circle .5 .5 .3 fill=red; }`。

#### 查询与向量运算

| 函数 | 返回值 |
| --- | --- |
| `bounds(geometry)` | 读取 `geometry.vertices` 中非空的 XYZ 点列，返回局部坐标系的轴对齐包围盒 `{min,max,center,size}`，各字段均为三分量数组 |
| `faceNormal(geometry,faceIndex)` | 从 0 开始按面索引查询，按顶点绕序返回单位法线 |
| `raycast(geometry,origin,direction)` | 从 `origin` 沿非零 `direction` 查询最近的双面交点，返回 `{point,distance,normal,faceIndex}`，未命中返回 `null` |
| `dot(a,b)` | 两个三分量向量的点积 |
| `cross(a,b)` | 按右手定则计算的叉积 |
| `normalize(v)` | 与三分量向量 `v` 同向的单位向量，零向量报错 |
| `project(view,point)` | 用显式相机投影世界坐标 `point`，结果与[第 9.6 节](#96-编译期投影查询)的 `camera.project` 格式和裁剪规则相同 |

面查询使用几何对象自身的坐标，要求所查面为共面凸多边形。射线方向自动归一化，`distance` 为实际距离。命中边界或起点也算相交，平行的面跳过。等距时取面序靠前者，`normal` 保持面的绕序。

`project` 不读取或修改当前三维相机，可以单独在二维 SVG 中使用。`view` 是普通对象，接受 `eye`、`target`、`up` 三分量数组和 `near`、`far`、`mode`、`fx`、`fy`、`cx`、`cy`，含义及缺省值见第 9.2 节。用 `viewBox` 数组或字符串指定视口，省略时使用根画布。画布外须提供 `viewBox` 或完整的 `fx fy cx cy`。仅提供完整内参且没有画布时，裁剪只检查近远面。

```vela
!vela 0.5;
import {project} from "std:3d";

svg "0 0 240 160" {
  const view={eye:[3,2,7],fx:180,fy:180};
  for(const point of [[0,0,0],[0,1,0],[0,2,0]]) {
    const p=project(view,point);
    if(p && p[5]) {
      circle $(p[0]) $(p[1]) $(.1*p[2]) fill=#168197;
    }
  }
}
```

## 10 声音事件

`!sound [track_id] duration wave [begin=time];` 在根 `svg` 内的二维内容中生成一段声音。两个位置参数时使用声轨 0，三个时首项为声轨编号（0 至 255 的整数）。可用 `const` 为编号命名。唯一的具名参数为 `begin`，也可用属性包传入。波形可直接写成函数，或通过[音频标准库](#105-音频标准库)合成。

```vela
!vela 0.5;
import {noise} from "std:audio";
svg "0 0 40 40" {
  const ts=[.5,.54,.66], drum=1;
  !timeline $ts {
    circle 20 20 6 { animate r values=$((t,i)=>[6,12,6][i]); }
  }
  !sound $drum $ts $((s,n)=>.2*noise(n,42)*Math.exp(-40*s));
}
```

### 10.1 开始时间与持续时间

- `!sound [track_id] $ts $wave;` 在时长位置接受[第 2.5 节](#25-时间轴与函数采样)的时间标记数组。读取参数时固定首尾作为绝对起止时间，不继承时间轴的起点，也不能再指定 `begin`。中间标记不会分割声音或重置回调，可在波形函数中用 `ts[i]-ts[0]` 取得局部秒数。
- 单独指定时长时，`duration` 是有限正时长，`begin` 是有限非负的绝对开始时间。数字以秒计，也可写 `.16s` 或 `160ms`。计算插入可返回数值或相同格式的字符串。
- 使用单独时长且省略 `begin` 时沿用当前 `!timeline` 的开始时间，两者均省略时为 0。若时间轴的开始时间不是上述格式，须为声音显式指定 `begin`。事件上显式的值覆盖默认值。时间轴从 1 秒开始时，`begin=200ms` 仍从第 0.2 秒开始。内层时间轴独立设置。时间轴的 `dur` 不截短声音。
- 声音所在的时间轴只允许省略 `repeatCount` 或设为 1，不接受 `repeatDur`、`end`。纯视觉时间轴仍可循环。重复声音用循环生成事件，整件作品可在播放器中循环。
- 每次执行 `!sound` 产生一个事件，与同批次节点一起提交。`plane` 和带 `uv` 的 `mesh` 的二维子块可发声，三维几何块中不能直接发声。重复的视觉采样时刻、投影、裁剪、贴图三角形和 SVG `use` 都不会再次发声。

### 10.2 波形采样

令 `Fs=sampleRate`，`Q(x)=floor(x×Fs+0.5)`，时间以秒计。事件占用全局帧区间 `[K,K+N)`，长度 `N` 至少为 1。

- 单独指定时长时，`K=Q(begin)`，`N=Q(duration)`。开始时间和长度独立取整，相邻事件可能重叠或相隔一帧。
- 使用时间标记时，`K=Q(ts[0])`，`N=Q(ts.at(-1))-K`。相邻事件共用同一个端点时恰好衔接。

字段从左到右求值。声明处按 `n=0…N−1` 的顺序调用 `wave(s,n)`，`s=n/Fs` 是片段内的局部秒数。返回有限数或 `[左,右]` 两个有限数，整个事件须保持同一形式。每帧立即复制为有限 float32 值。视觉回调的 `t` 是归一化时间，声音与画面可[共用一张节拍表](../examples/beats.vela)，把 `t` 乘以动画秒数即可得到相应偏移量。

波形函数遵循现有闭包与副作用规则。更改采样率会改变调用次数，写入外层变量或使用 `Math.random()` 可能影响后面的画面。需要可重复的噪声时可从 `std:audio` 导入 `noise`。

仅编译画面时，编译器仍按顺序求值并检查声音声明的参数。能够确定采样不会影响后续求值时，跳过波形回调及其采样预算。有可观察的副作用或无法判定时仍按顺序采样。画面编译不混音。完整媒体编译、`check` 和 `steps` 执行所有声音事件并检查采样结果及混音。

### 10.3 混音

所有声轨共享时间轴，默认混合全部事件。选轨只影响参与混音的事件，保留所有事件的求值、采样和原始顺序。各轨长度统一到全部声音事件中的最晚结束帧，未使用的声轨为静音。峰值检查只针对选中的混音。

音轨第 0 帧对应 SVG 的 0 秒，空白区间填静音。单个数值等量送入左右声道。按事件提交顺序用 binary64 逐声道累加，单个声源可以超出 `[-1,1]`。转为最终 float32 前检查混音峰值，默认超出 `[-1,1]` 报 `E_AUDIO_CLIP`，选择 `clip=hard` 时截到边界并统计受影响的帧。WAV 导出将每个样本 `x` 量化为 `floor(x×32768+0.5)`，限制在 `[-32768,32767]`。

### 10.4 MDCT 波形

从 `std:audio` 导入的 `mdct(data)` 在调用时校验并固定频谱数据，返回可复用的单声道波形函数。此后修改输入数组不影响返回值。首次读取有效范围内的波形时执行逆变换并缓存结果，画面中的直接调用也可读取波形。声轨、开始时间和持续时间由 `!sound` 指定。

```vela
!vela 0.5;
import {mdct} from "std:audio";
const frames=[-9,0,-12].map(d=>[d,[27,9,-9]]);
const bands=[[92,104,[0,-24],[2,-48]]];
const voiceData=[
  [16000,512,9],
  [1,-12,frames,bands],
  [6,-18,frames]
];
const voice=mdct(voiceData);
svg { !sound 1 288ms $voice begin=1s; }
```

`data` 是数组 `[[rate,hop,quant],...groups]`。首项的三个数均为正整数，依次为源采样率（Hz）、相邻帧中心相隔的源样本数和量化系数的绝对值上限。下文的帧均指频谱帧，编号从 0 开始。记 `H=hop`，第 `m` 帧的中心在事件开始后 `m*H/rate` 秒，窗长为 `2*H` 个源样本。

| 数据 | 数组 | 含义 |
| --- | --- | --- |
| 组 | `[start,gainDb,frames,bands]` | 从事件内第 `start` 帧开始，共用基础增益 `gainDb`。组长由数据决定，末项 `bands` 可省略，默认为 `[]` |
| 帧 | `[gainOffsetDb,...runs]` | `frames[i]` 对应第 `start+i` 帧。帧增益偏移只作用于本帧的主频谱。`[0]` 占一帧，主频谱全零 |
| 连续频点 | `[k,...q]` | 从频点 `k` 起依次写入一个或多个有符号整数，每项在 `[-quant,quant]` 内。未写入的频点为 0 |
| 噪声频带 | `[lo,hi,...points]` | 在频点区间 `[lo,hi)` 内给主频谱系数为 0 的频点填入噪声 |
| 控制点 | `[i,db]` | 相对组起点的帧号和相对组基础增益的分贝值。每个频带至少一个控制点，帧号严格递增 |

例中每帧间隔 32 ms。`[27,9,-9]` 分别将频点 27 和 28 设为 9 和 −9。两组复用相同的三帧，第二组晚 160 ms，主频谱低 6 dB，省略噪声频带。

`groups`、`frames`、`bands` 依次为组、帧和噪声频带的列表，均可为空。帧号和频点下标为非负整数。每帧有 `H` 个频点，同帧的连续频点段不得越界或重叠。频带满足 `0≤lo<hi≤H`，同组的噪声频带互不重叠。

所有分贝值、组增益与偏移相加后的分贝值、换算后的增益及同帧同频点的合计系数均须有限。整数的绝对值不得超过 9007199254740991，包括绝对帧号 `start+i` 和噪声序号 `m*H+k`。结构、类型或范围不合法时报 `E_TYPE`。窗长受数组长度预算限制。

**系数**　频点 `k` 的中心频率为 `(k+0.5)*rate/(2*H)` Hz。令 `G(d)=10**(d/20)`。量化值 `q` 对应的主频谱系数为

```text
G(gainDb + gainOffsetDb) × q × |q| / quant²
```

**噪声**　频带在首尾控制点之间按帧号对分贝值线性插值，区间外不填充。频带可以延伸到 `frames` 末尾之后，缺少的帧按 `[0]` 处理。设插值结果为 `d`，对该频带内待填充的各频点取 `noise(m*H+k,42)`，将这组数等比缩放到平方和的平方根等于 `G(gainDb+d)`。全零时保持为零。

**合成**　各组独立计算主频谱和噪声。先按绝对帧号 `m` 和频点 `k` 合计各组系数，得到 `a[m,k]`，再对该帧做逆变换。将下式的值加到源样本 `(m−1)H+r`，其中 `0≤r<2H`，舍去负下标。组边界不截断窗口。

```text
w(r) = sin(π(r+0.5)/(2H))
x(r) = w(r) × Σₖ a[m,k] cos(π(r+0.5+H/2)(k+0.5)/H)
```

返回的函数只读取第一个参数 `s`，即有限的局部秒数。负时间返回 0。其余时间对应源样本位置 `s*rate`，非整数位置在相邻样本间线性插值，没有贡献的样本取 0。`!sound` 仍按 `sampleRate` 取样，超出事件时长的部分舍去。

### 10.5 音频标准库

通过[具名导入](#111-导入和导出)使用 `std:audio`。例如，下面的三个圆按顺序放大并发声。横坐标决定左右声像，音符的时间标记同时控制半径变化和声音起止。

```vela
!vela 0.5;
import {sine,fade,gain,pan} from "std:audio";
svg "0 0 160 40" {
  for(const [at,x,f] of [[0,20,440],[.3,80,554],[.6,140,660]]){
    const ts=[at,at+.02,at+.2];
    !timeline $ts {
      circle $x 20 5 fill=#168197 {
        animate r values=$((t,i)=>[5,14,5][i]);
      }
    }
    const note=fade(gain(sine(f),.15),.2);
    !sound $ts $(pan(note,x/80-1));
  }
}
```

表中 `w` 表示[波形函数](#102-波形采样)，可以是手写回调或库函数生成的波形。除 `noise` 和单位换算外，下列函数均返回波形函数。构造波形时固定参数和输入数据，手写回调在采样时求值。所有时间参数用秒，频率用 Hz，数值须有限。等号后为参数默认值。

**动态参数**　振荡器频率 `freq`、占空比 `duty`、增益 `value`、声像 `p`、滤波器频率 `f` 和品质因数 `q` 均可传数值或单声道函数 `(s,n)=>数值`，构造时检查常量，采样时逐帧检查回调结果。例如 `sine(s=>440+8*Math.sin(32*s))` 产生颤音，`lowpass(saw(110),envelope([[0,3000],[.2,500]]))` 在 0.2 秒内逐渐滤去高频。

**状态与声道**　每个 `!sound` 事件从头运行标准库的振荡器、滤波器和延迟线。在同一组合中多次引用同一个标准库波形，例如 `stereo(w,w)`，每帧只计算一次该波形。手写回调保留原有闭包和副作用语义。把同一个手写回调分别用作两个输入时，每帧调用两次。除特别说明外，处理器保留输入声道数。淡出、延迟和混响都不会延长事件，保留尾音时须给 `!sound` 留出相应时长。

**直接取样**　固定频率的振荡器、`envelope`、`sample` 等可按局部秒数直接取值，例如 `sine(1)(.25)` 返回 1。动态频率的振荡器、粉红噪声、滤波器、延迟、混响和压缩器，以及包含这些处理步骤的波形都依赖先前样本。直接调用时须从 `n=0` 开始按顺序传入 `s=n/sampleRate`，可省略第二个参数 `n`。再次从 0 开始可重新采样。事件内外直接取样的状态相互独立。

#### 信号源与单位

| 函数 | 结果 |
| --- | --- |
| `sine(freq)`、`saw(freq)`、`square(freq,duty=.5)`、`triangle(freq)` | 单声道正弦波、锯齿波、脉冲波、三角波。相位以周为单位，从 0 开始。固定频率时相位为 `s*freq`，频率由函数给出时每帧累加 `freq/sampleRate`。`0≤freq≤sampleRate/2`，`0<duty<1`。锯齿波和脉冲波用 PolyBLEP 平滑跳变，三角波用 PolyBLAMP 平滑折角 |
| `noise(n,seed=0)` | 返回单个确定性噪声值，范围为 [−1,1)。`n` 和 `seed` 为 0 至 9007199254740991 的整数。取该种子对应的 SplitMix64 序列第 `n+1` 个值，乘 2 再减 1。独立于 `Math.random()` 和 `!seed` |
| `white(seed=0)`、`pink(seed=0)` | 单声道白噪声、粉红噪声，种子范围同 `noise`。白噪声第 `n` 个样本等于 `noise(n,seed)`，粉红噪声叠加以不同速率更新的噪声 |
| `sample(data,rate=sampleRate)` | 复制非空 PCM 数组，元素全为数值或全为 `[左,右]`。`rate` 为正安全整数。采样率相同时逐帧读取原值，其余情况在位置 `s*rate` 处对相邻样本做线性插值，越界样本取 0 |
| `mdct(data)` | 解码分组频谱，见[第 10.4 节](#104-mdct-波形) |
| `hz(midi)`、`amp(db)`、`db(amp)` | 返回数值。`hz` 按十二平均律计算 `440*2**((midi-69)/12)`。`amp` 将分贝转为振幅倍率 `10**(db/20)`，`db` 对正振幅倍率做逆换算 |

#### 包络与组合

| 函数 | 结果 |
| --- | --- |
| `fade(w,d,a=.005,r=.02)` | 在时长 `d>0` 内线性淡入 `a` 秒、淡出 `r` 秒。两段重叠时取较小增益。两者均非负，0 表示跳过该段，区间外静音 |
| `adsr(d,a,decay,sustain,r)` | 单声道线性包络，可作 `gain` 的第二个参数。用 `a` 秒从 0 上升到 1，用 `decay` 秒降到 `sustain` 并保持，最后 `r` 秒降到 0。总时长 `d>0`，三个分段时长非负且总和不超过 `d`，保持电平在 [0,1]，区间外取 0 |
| `envelope(points)` | 按非空的 `[[秒,值],...]` 控制点线性插值，返回单声道包络。构造时复制控制点。时间非负且严格递增，区间外保持最近端点值 |
| `gain(w,value)` | 各声道乘以线性振幅倍率 `value` |
| `mix(...waves)` | 将一个或多个波形按传入顺序逐声道相加，不做归一化。含双声道波形时，单声道值同时加到左右声道 |
| `pan(w,p)` | 将单声道波形按等功率分配给左右声道，增益分别为 `sqrt((1-p)/2)` 和 `sqrt((1+p)/2)`。−1 为最左，0 为中央，1 为最右 |
| `stereo(left,right)` | 两个单声道波形分别作为左右声道 |

#### 滤波与效果

| 函数 | 处理方式 |
| --- | --- |
| `lowpass(w,f,q=.707)`、`highpass(w,f,q=.707)`、`bandpass(w,f,q=1)`、`notch(w,f,q=1)` | 低通、高通、带通、陷波。用二阶状态变量滤波器分别处理各声道。`0<f<sampleRate/2`，`0.001≤q≤1000` |
| `delay(w,time,feedback=0,mix=.5)` | 延迟 `0<time≤10` 秒，就近取整到至少一个样本，反馈系数在 (−1,1)。`mix` 为 [0,1] 内的湿声占比，0 只输出原声，1 只输出延迟声 |
| `reverb(w,decay=1.5,mix=.25)` | 四条并联反馈延迟线产生混响。衰减 60 dB 的时间满足 `0<decay≤60`，`mix` 同 `delay` |
| `compress(w,threshold=-18,ratio=4,attack=.01,release=.1)` | 压缩超过阈值的振幅，双声道按较大峰值共用增益。阈值在 [−300,0] dB，压缩比至少为 1，响应和恢复时长均为正 |
| `limit(w,ceiling=1)` | 将每个样本截到 `[-ceiling,ceiling]`，上限为正。最终混音仍按[第 10.3 节](#103-混音)检查峰值 |
| `distort(w,drive=1)` | 对每个样本 `x` 计算 `tanh(drive*x)`，驱动倍率为正 |

## 11 模块

每个文件可以从标准库或其他 `.vela` 文件静态导入具名绑定。入口文件负责输出文档，库文件通过声明提供可复用的计算、图形和声音。入口和各个库文件独立声明版本，版本号可以不同。

### 11.1 导入和导出

`lights.vela`

```vela lights.vela
!vela 0.5;
const glow="#ed943f";
export const radius=8;
export function slot(i){return 20+30*i;}
export macro lantern(x,y,r=radius){
  ellipse $x $y $r $(r*1.2) fill=$glow {
    animate opacity values=$([.6,1,.6]);
  }
}
```

`main.vela`

```vela main.vela
!vela 0.5;
import { lantern as lamp, slot } from lights;
svg "0 0 100 40" {
  !timeline dur=2s repeatCount=indefinite {
    for(let i=0;i<3;i++){ lamp(slot(i),20); }
  }
}
```

- `import` 紧接版本声明，先于其他顶层语句。导入文件模块时，花括号内至少有一个名称。具名列表允许末尾逗号。`as` 指定本地名称，省略时沿用导出名。`as` 和 `from` 在其他语句中仍可作为标识符。
- 标准模块名 `stdModule` 用单引号或双引号包围，禁止转义。`import {box as cuboid} from "std:3d";` 将[三维建模标准库](#99-三维建模标准库)的 `box` 绑定为 `cuboid`。`import {sine} from "std:audio";` 导入[音频标准库](#105-音频标准库)的正弦振荡器。其他以 `std:` 开头的名称报错。两个标准模块均允许空列表，导入时不查找文件。
- `from` 后的裸标识符指定同目录的模块。`from lights` 等价于 `from "./lights.vela"`。编译器按发起导入的文件所在目录解析，不读取同名变量，也不搜索其他目录。两种写法指向同一文件时只初始化一次。
- 跨目录导入、文件名含连字符或与保留字重名时，使用带引号的相对路径，如 `from "../lib/lights.vela"` 或 `from "./night-sky.vela"`。`modulePath` 用单引号或双引号包围，禁止转义，以 `./` 或 `../` 开头，以 `.vela` 结尾，目录分隔符为 `/`。宿主限定可访问的项目范围。
- `export` 可修饰顶层 `const`、`function` 和 `macro`。多绑定或解构声明导出其中的全部名称。其余声明只在本文件内可见。导入名与顶层声明共享名称空间，不得重名。内层可以遮蔽导入名。
- 导入名为只读绑定，所指的数组或对象仍遵循第 4 节的引用语义。默认导入、命名空间导入、转导出与动态导入均不在本版语法内。

### 11.2 初始化和调用

编译器先检查所有依赖的语法和导出名，再开始求值。入口或任一依赖导入 `std:3d` 时，链接阶段即加载 C++ 三维扩展。即便导入列表为空或没有调用导入的函数，扩展不可用时也会在导入处报 `E_BACKEND`。沿各文件中导入的书写顺序深度优先访问，先初始化依赖，最后执行入口。循环导入报错。同一模块在单次编译中只初始化一次，多条路径导入同一模块的绑定共享值。不同编译之间不共享模块状态。

库顶层只接受导入及 `const`、函数和宏声明。库的初始化器及其调用的函数不能执行 `!seed`、`Math.random()`、`getCTM()`、`getLocalMatrix()` 或 `camera.project()`。将这类计算放在入口执行期间调用的函数或宏中。从 `std:audio` 导入的 `noise(n,seed)` 和 `mdct(data)` 可用于初始化。

函数与宏捕获声明处的词法环境。例中 `lamp` 可以访问 `glow` 和 `radius`，即使入口没有导入它们。宏调用继承当前位置的时间轴、变换、三维空间和音轨上下文。直接把相互遮挡的几何宏放在同一个 `!space3d` 中。宏只在调用时产生节点或声音事件，每次调用独立展开。输出的 ID 和本地引用在整份 SVG 中统一解析，重复调用时可用参数区分 ID。

## 附录 文法摘要

方括号表示可选项，花括号表示重复，双引号表示终结符。`expr` 的运算符和优先级见第 4 节。`computationBlock` 只包含计算语句，内部的分支和循环继承这一限制。下列模式用于声明和参数，解构赋值还允许将绑定目标替换为可写的属性或下标。形参、解构模式和跳转还须满足第 5、6 节的上下文规则。`space`、`setting` 和空间图元遵守第 9 节的位置限制。`rawText` 两端的 `=` 数量相同，`rawCharacters` 截止到第一个匹配的结束分隔符之前（见第 2.3 节）。

```ebnf
file       = "!vela" version ";"
             ( { import } { visual | export } | "!raw-svg" string ";" ) ;
version    = digit { digit } "." digit { digit } ;
digit      = "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" ;
import     = "import" "{" ( names "}" "from" ( identifier | modulePath )
                          | [ names ] "}" "from" stdModule ) ";" ;
names      = named { "," named } [ "," ] ;
named      = identifier [ "as" identifier ] ;
export     = "export" ( "const" initialized { "," initialized } ";" | function | macro ) ;
visual     = statement | element | special | macro | space | setting | timeline | sound ;
sound      = "!sound" [ value ] value value { attribute | spread } ";" ;
timeline   = "!timeline" [ value ] { attribute | spread } block ;
space      = "!space3d" { attribute | spread } block ;
setting    = ( "!camera" | "!intrinsic" | "!light" | "!orbit" )
             { value } { attribute | spread } ";" ;
element    = name { value } { attribute | spread } ( ";" | block | rawText ) ;
rawText    = "{" { "=" } "|" rawCharacters "|" { "=" } "}" ;
attribute  = name "=" value ;
spread     = "..." ( identifier | "(" expr ")" ) ;
value      = atom | string | "$" identifier | "$(" expr ")" ;
name       = QName | quotedQName ;
special    = ( "!text" | "!cdata" | "!comment" ) value ";"
           | "!pi" target value ";" ;
block      = "{" { visual } "}" ;
macro      = "macro" identifier parameters block [ ";" ] ;
parameters = "(" [ parameter { "," parameter } [ "," ] ] ")" ;
parameter  = pattern [ "=" expr ] | "..." pattern ;
pattern    = identifier | arrayPattern | objectPattern ;
arrayPattern  = "[" { [ parameter ] "," } [ parameter ] "]" ;
objectPattern = "{" [ member { "," member } [ "," ] ] "}" ;
member     = identifier [ "=" expr ] | fieldName ":" pattern [ "=" expr ] | "..." identifier ;
fieldName  = identifierName | jsString | number | "[" expr "]" ;
object     = "{" [ field { "," field } [ "," ] ] "}" ;
field      = identifier | fieldName ":" expr | "..." expr ;
array      = "[" [ argument { "," argument } [ "," ] ] "]" ;
arguments  = "(" [ argument { "," argument } [ "," ] ] ")" ;
argument   = [ "..." ] expr ;
statement  = binding ";" | expr ";" | seed | function | block | condition | loop | selection
           | "return" [ expr ] ";" | "break" ";" | "continue" ";" ;
seed       = "!seed" [ number | "$" identifier | "$(" expr ")" ] ";" ;
binding    = "const" initialized { "," initialized } | "let" mutable { "," mutable } ;
initialized = pattern "=" expr ;
mutable    = initialized | identifier ;
function   = "function" identifier parameters computationBlock [ ";" ] ;
condition  = "if" "(" expr ")" block [ "else" ( block | condition ) ] ;
loop       = "while" "(" expr ")" block
           | "do" block "while" "(" expr ")" ";"
           | "for" "(" [ binding | expr ] ";" [ expr ] ";" [ expr { "," expr } ] ")" block
           | "for" "(" ( "let" | "const" ) pattern "of" expr ")" block ;
selection  = "switch" "(" expr ")" "{" { label { visual } } "}" ;
label      = "case" expr ":" | "default" ":" ;
```
