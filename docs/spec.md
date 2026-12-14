# VELA 0.4 语言规范

[执行模型](#1-执行模型) · [SVG 结构与值](#2-svg-结构与值) · [名称与引用](#3-名称命名空间与引用) · [数据与表达式](#4-数据与表达式) · [绑定与控制流](#5-绑定与控制流) · [函数与宏](#6-函数与宏) · [内置 API](#7-内置-api) · [JavaScript 兼容边界](#8-javascript-兼容边界) · [三维空间](#9-三维空间) · [声音事件](#10-声音事件) · [文法摘要](#附录-文法摘要)

## 1 执行模型

VELA 是生成 SVG/XML 和可选音轨的编译期语言。解析器先检查整个文件的语法，包括未执行的分支，再构造语法树。解释器依次执行语句、求值并生成节点和声音事件。序列化器按生成顺序写出 XML，不添加排版空白。生成的 SVG 动画、CSS 和字面脚本留给浏览器执行。音轨与 SVG 分开生成，详见[音画导出](usage.md#音画导出)。

文件使用 UTF-8 和 `.vela` 扩展名。开头可有一个 BOM。第一个语句为 `!vela 0.4;`。编译器也接受 `!vela 0.3;` 和 `!vela 0.2;`。0.3 起支持 SVG 属性数组、时间轴、编译期几何 API、投影查询和三维指令。0.4 新增 `!sound`、内置函数 `noise` 和常量 `sampleRate`。标识符和 XML 名称区分大小写。

```vela
!vela 0.4;
const r=8;
svg "0 0 100 40" {
  circle 20 20 $r fill=#197b92;
  text 40 24 { !text "VELA"; }
}
```

结构化文档展开后恰有一个 SVG 命名空间的 `svg` 根元素。根外可放处理指令、XML 注释和仅含空格、制表符、回车或换行的文本。

另一种文档形式是版本头后仅有 `!raw-svg "整份文档";`。它要求一个双引号或三双引号字符串，不解析内部结构。

文件顶层、元素内容和宏体是视觉上下文，可以混写计算语句与节点。函数体是计算上下文。分支、循环和内层块继承所在的上下文。只有实际执行到的视觉语句才会产生节点，循环每次迭代和宏每次调用的结果都插入当前位置。

词法单元之间可放空白、`//` 行注释或 `/* … */` 块注释。源码注释不产生 XML 节点。语句按文法显式写分号。函数和宏声明的结束花括号后可附一个分号。

## 2 SVG 结构与值

### 2.1 元素头

`tag key=value;` 表示叶节点，`tag key=value { … }` 表示有子节点的元素。任意元素和属性均可按 XML 名称书写。在视觉语句起点，关键字、函数调用和赋值等会进入计算语法。给有歧义的 XML 名称加双引号，如 `"function" "class"=item;`。独立的计算表达式可以加括号。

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

文本和属性内容按实际字符书写，序列化器负责 XML 转义。源码缩进不产生文本节点。用 `!text " ";` 显式写出一个空格。混合内容中的前后空白和各类节点的相对次序都会保留。

```vela
!vela 0.3;
svg {
  style { !text """.label { fill: navy; }"""; }
  text 5 20 "class"=label {
    !text "Hello ";
    tspan font-weight=bold { !text VELA; }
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

结构化内容遵循 XML 1.0 字符范围。CDATA、注释和处理指令的数据不能含回车。CSS 和脚本可在 `style`、`script` 元素中用 `!text` 或 `!cdata` 承载。

### 2.4 动画与数组

`animate`、`animateTransform`、`animateMotion`、`mpath` 和 `set` 直接生成同名 SVG 元素。字符串按原值写出。从 0.3 起，SVG 命名空间中还允许以下数组插入，位置参数、具名属性和属性包遵循相同规则。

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

`!timeline` 是 0.3 引入的视觉块，可以在根 `svg` 内的二维内容中使用。它创建块作用域，节点按原顺序输出，不生成额外的 XML 元素。声音事件如何使用 `begin` 见[第 10 节](#10-声音事件)。

```vela
!vela 0.3;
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
!vela 0.3;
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
!vela 0.3;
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
!vela 0.3;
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
| `sampleRate` | 0.4 起只读的全局 Number，值为本次编译的音频采样率（Hz），默认 48000，可选 44100 |
| `noise(n[,seed])` | 0.4 起按序号取确定性噪声，范围为 [−1, 1)。`n` 和 `seed` 均为 0 至 9007199254740991 的整数，默认种子为 0。取该种子对应的 SplitMix64 序列第 `n+1` 个值，乘 2 再减 1。独立于 `Math.random()` 和 `!seed` |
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
!vela 0.3;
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
!vela 0.3;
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
!vela 0.3;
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
!vela 0.3;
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
!vela 0.3;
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
!vela 0.3;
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
| `try/catch`、`throw`、模块、`async/await` | 无对应语法。编译诊断由调用方处理 |
| `Date`、`eval`、浏览器文档树、文件和网络接口 | 无对应编译期内置对象或方法 |

## 9 三维空间

### 9.1 作用域和继承

`!space3d { … }` 在根 `svg` 的子节点位置生成一批标准 SVG 节点。块内执行编译期语句、循环和宏，先收集世界坐标、面和样式，块结束时统一计算可见部分。同一块的图元彼此遮挡。不同块及其间的二维节点按源码展开顺序叠放，各块互不消隐。空间不能嵌套。普通 SVG 元素保留第 2 节的签名。

```vela
!vela 0.3;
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
    text 0 -2 0 text-anchor=middle { !text "Orthographic"; }
  }
}
```

- `!camera` 和 `!intrinsic` 均可省略。每项优先取当前块的声明，其次继承上一块的值，首次使用时采用默认值。两条指令的先后不限。
- 省略整条指令表示继承。显式声明时，未写的字段取系统默认值。空指令 `!camera;`、`!intrinsic;` 分别恢复默认相机和默认透视内参。
- 继承依据同一文档的执行顺序，包括宏调用和循环迭代。未执行的分支不影响配置。单独一次编译不读取其他文档的设置。
- `!light` 和 `!orbit` 只作用于当前块。每种配置指令在一个块中最多执行一次，须在第一个图元或三维 `g` 之前。配置指令本身不输出 XML。
- 块内的计算语句遵守第 4 至 7 节。空间几何专用字段还接受数组。每个图元在收集时固定局部坐标、索引、样式和变换轨迹。后续修改数组不影响已收集的几何。

### 9.2 坐标系、外参与内参

世界坐标系为右手系，Y 向上。空间数值为绝对值不超过 `1e24` 的有限数，长度不带单位。指令的数值和向量可由 `$name`、`$(expr)` 提供。向量接受数组或以空白、逗号分隔的字符串。

默认相机在 `(0,0,10)`，看向原点，竖直视场角为 60°。设根 `viewBox` 为 `x y W H`，默认主点为 `(x + W/2, y + H/2)`，默认透视焦距为 `fx = fy = H / (2 tan 30°)`。没有 `viewBox` 时以 `(0,0)` 为原点，分别读取无单位或带 px 的宽高。无法确定的宽、高分别按 300、150 计算内参。推定的宽高不写入 SVG，也不作为额外裁剪边界。

```vela
!vela 0.3;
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
| `text` | `x y z` | 朝向屏幕的标签，字号使用画布单位。子块支持计算语句和 `!text` |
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
!vela 0.3;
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

每个面至少含三个互异的有效整数索引，末尾不重复首点。参与遮挡的面需为共面凸多边形。网格整体可以凹陷、开口、带孔或与其他网格相交。单个凹面或非平面四边形须先拆成三角形。共享索引的无向边只描一次，三角网格中的对角线也属于原始边。

| `mesh` 模式 | 可见结果 |
| --- | --- |
| `mode=solid`，默认 | 绘制可见填充和显式描边。无贴图时面默认黑色。`fill=none` 时保留遮挡，按消隐线框绘制 |
| `mode=hidden` | 隐去填色，保留遮挡。只绘制可见边，默认 `stroke=currentColor` |
| `mode=wireframe` | 忽略该网格的面，仅绘制边。边仍可被同一块的其他遮挡面遮住 |

`rect`、`polygon`、`circle` 和 `ellipse` 设 `fill=none` 时只绘制轮廓，不遮挡其他图元。遮挡面按双面不透明处理，不支持半透明混合。样式表、渐变透明度和后续脚本不参与编译期深度计算。方向光仅作用于 `#rgb` 或 `#rrggbb` 填色的面。按变换后的顶点绕序求单位法线 N，光源方向归一化为 L，每个 RGB 分量乘以 `ambient + (1 − ambient)·max(0, N·L)` 后舍入。反向绕序改变亮度，不会剔除该面。

消隐按投影重叠区逐段、逐面计算。透视使用 `1/D`，正交使用 `−D`，数值越大越靠前。两者均可在投影面内线性插值。相交处切分并移除隐藏片段，共面重合区域中后写的面优先。切分产生的辅助边不描线。同一图元的同色填充可合并公共边，贴图三角形保留各自的映射。先输出可见填充，再输出可见线条，最后输出锚点未被遮挡的标记和文字。线条按中心线消隐，文字和标记按锚点整体判断。不同空间块之间仅按二维绘制顺序合成。

#### 可见路径的整理

三维多边形允许连续重复的坐标和重复的闭合点。去重后必须至少剩下三个顶点。索引网格仍遵守面索引的互异要求。

裁剪和消隐完成后，编译器删除同一条可见路径中的连续重复点，以及位于前后两点之间的共线点。折返点和可见区间的端点保留。闭合填充轮廓也检查首尾处的共线点。普通二维 SVG 的路径数据不参与这一步。

同一网格内，只有在原始顶点索引处相接的可见边才可合并。裁剪和遮挡产生的端点不用于连接。实线默认只合并直线上的连续边。指定 `stroke-linecap=round` 且 `stroke-linejoin` 省略或为 `round` 时，允许连接转角并使用圆角接合。虚线、有类名的图元和根 `svg` 带 `class` 或 `style` 的场景保留独立网格边。

#### 可见区域与 clipId

给有填充的 `rect`、`polygon`、`circle`、`ellipse`、`plane` 或 `mode=solid` 的 `mesh` 设置 `clipId`，可将图元消隐后的可见区域导出为 SVG `clipPath`。图元仍照常绘制。`clipId` 的值为不含空白、不带 `#` 前缀的非空 ID，与文档中的其他 ID 共用第 3.2 节的引用规则。

裁剪区域在根画布坐标中随图元和遮挡物的运动更新。它合并各可见面的填充区域，保留孔洞，忽略描边、透明度和贴图内容。完全被遮挡时区域为空。将 `clip-path="url(#...)"` 用于二维内容时，内容保持自身坐标。要让图案贴合曲面，见[网格贴图](#98-网格贴图)。

下例中，立柱左右移动，白色横线上下移动。两者共用一组采样时刻。`clipId=panel` 使白线只出现在立柱没有遮挡的蓝色区域。

```vela
!vela 0.3;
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
!vela 0.3;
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
| `!light` | `direction` 或单个位置向量表示光源方向，也可分别写 `x y z`。`ambient` 为环境光比例 |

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
!vela 0.3;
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
!vela 0.3;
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

## 10 声音事件

`!sound [track_id] duration wave [begin=time];` 在根 `svg` 内的二维内容中生成一段声音。两个位置参数时使用声轨 0，三个时首项为声轨编号（0 至 255 的整数）。可用 `const` 为编号命名。唯一的具名参数为 `begin`，也可用属性包传入。

```vela
!vela 0.4;
svg "0 0 40 40" {
  const at=.5, drum=1;
  circle 20 20 6 { animate r values="12;6" dur=160ms begin=$at; }
  !sound $drum 160ms $((s,n)=>.2*noise(n,42)*Math.exp(-40*s)) begin=$at;
}
```

### 10.1 开始时间与持续时间

- `duration` 是有限正时长，`begin` 是有限非负的绝对开始时间。数字以秒计，也可写 `.16s` 或 `160ms`。计算插入可返回数值或相同格式的字符串。
- 省略 `begin` 时沿用当前 `!timeline` 的开始时间，两者均省略时为 0。若时间轴的开始时间不是上述格式，须为声音显式指定 `begin`。事件上显式的值覆盖默认值。时间轴从 1 秒开始时，`begin=200ms` 仍从第 0.2 秒开始。内层时间轴独立设置。时间轴的 `dur` 不截短声音。
- 声音所在的时间轴只允许省略 `repeatCount` 或设为 1，不接受 `repeatDur`、`end`。纯视觉时间轴仍可循环。重复声音用循环生成事件，整件作品可在播放器中循环。
- 每次执行 `!sound` 产生一个事件，与同批次节点一起提交。`plane` 和带 `uv` 的 `mesh` 的二维子块可发声，三维几何块中不能直接发声。重复的视觉采样时刻、投影、裁剪、贴图三角形和 SVG `use` 都不会再次发声。

### 10.2 波形采样

令 `Fs=sampleRate`，`Q(x)=floor(x×Fs+0.5)`，以秒为单位分别计算开始帧 `K=Q(begin)` 和长度 `N=Q(duration)`。`N` 至少为 1。事件占用全局帧区间 `[K,K+N)`。开始时间和长度独立取整，相邻事件可能重叠或相隔一帧。

字段从左到右求值。声明处按 `n=0…N−1` 的顺序调用 `wave(s,n)`，`s=n/Fs` 是片段内的局部秒数。返回有限数或 `[左,右]` 两个有限数，整个事件须保持同一形式。每帧立即复制为有限 float32 值。视觉回调的 `t` 是归一化时间，声音与画面可[共用一张节拍表](../examples/beats.vela)，把 `t` 乘以动画秒数即可得到相应偏移量。

波形函数遵循现有闭包与副作用规则。只输出 SVG 也执行声音采样。更改采样率会改变调用次数，写入外层变量或使用 `Math.random()` 可能影响后面的画面。需要可重复的噪声时可用 `noise(n,seed)`。

### 10.3 混音

所有声轨共享时间轴，默认混合全部事件。选轨只影响参与混音的事件，保留所有事件的求值、采样和原始顺序。各轨长度统一到全部声音事件中的最晚结束帧，未使用的声轨为静音。峰值检查只针对选中的混音。

音轨第 0 帧对应 SVG 的 0 秒，空白区间填静音。单个数值等量送入左右声道。按事件提交顺序用 binary64 逐声道累加，单个声源可以超出 `[-1,1]`。转为最终 float32 前检查混音峰值，默认超出 `[-1,1]` 报 `E_AUDIO_CLIP`，选择 `clip=hard` 时截到边界并统计受影响的帧。WAV 导出将每个样本 `x` 量化为 `floor(x×32768+0.5)`，限制在 `[-32768,32767]`。

## 附录 文法摘要

方括号表示可选项，花括号表示重复，双引号表示终结符。`expr` 的运算符和优先级见第 4 节。`computationBlock` 只包含计算语句，内部的分支和循环继承这一限制。下列模式用于声明和参数，解构赋值还允许将绑定目标替换为可写的属性或下标。形参、解构模式和跳转还须满足第 5、6 节的上下文规则。`space`、`setting` 和空间图元遵守第 9 节的位置与版本限制。

```ebnf
file       = "!vela" ( "0.4" | "0.3" | "0.2" ) ";" ( { visual } | "!raw-svg" string ";" ) ;
visual     = statement | element | special | macro | space | setting | timeline | sound ;
sound      = "!sound" [ value ] value value { attribute | spread } ";" ;
timeline   = "!timeline" { attribute | spread } block ;
space      = "!space3d" block ;
setting    = ( "!camera" | "!intrinsic" | "!light" | "!orbit" )
             { value } { attribute | spread } ";" ;
element    = name { value } { attribute | spread } ( ";" | block ) ;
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
