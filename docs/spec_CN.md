# VELA 语言规范

[English](spec.md) · **简体中文**

[执行模型](#1-执行模型) · [SVG 结构与值](#2-svg-结构与值) · [名称与引用](#3-名称命名空间与引用) · [数据与表达式](#4-数据与表达式) · [绑定与控制流](#5-绑定与控制流) · [函数与宏](#6-函数与宏) · [内置 API](#7-内置-api) · [JavaScript 兼容边界](#8-javascript-兼容边界) · [三维空间](#9-三维空间) · [声音事件](#10-声音事件) · [模块](#11-模块) · [编译期验证](#12-编译期验证) · [文法摘要](#附录-文法摘要)

只读的 `time` 表示观察时刻，单位为秒。对同一份源码按时间和视口取帧，见[原生取帧与多版本协作](scene_CN.md)。

## 1 执行模型

编译器将项目链接成可复用的程序。场景的构造阶段绑定常量、创作参数和资源，观察阶段按输入计算属性及有限的结构选择。普通变量、函数、闭包与控制条件都传递依赖。作者使用同一套语法，无需标注求值阶段。

- `time`、`state`、`viewport` 和 `camera` 是只读的观察输入。宿主提供 JSON 对象 `state`，缺省为空对象。读取缺失字段得到 `undefined`。视口宽高以设备像素表示，裁剪不改变视口。未指定时取可静态读取的画布尺寸，否则为 300 × 150。相机见第 9 节。
- 观察条件下的分支都会检查名称和作用，求值仍遵循短路规则。函数可使用局部临时值，动态计算不能改写外部捕获或发起外部调用。只读输入数组可直接用 `for(const p of state.points)` 遍历。其他动态循环须有可证明的上限或指定有限步数预算（`--max-steps`）。超出预算报 `E_BUDGET`，不会截断结果。递归和集合规模仍须有限界。
- `check` 校验程序，`build` 生成可复用的 `.vprog`，保留观察输入和参数供后续绑定。`export` 可从源码或已构建的程序导出作品。详见[音画导出](usage_CN.md#音画导出)。

文件使用 UTF-8 和 `.vela` 扩展名。开头可有一个 BOM。标识符和 XML 名称区分大小写。

每个文件的第一条语句是版本声明，例如 `vela! 0.9;`。版本号由两组连续的十进制数字组成，中间用一个点分隔。编译器对所有文件应用当前语言规则，声明的版本号不影响语法、可用功能或执行语义。

```vela
vela! 0.9;
const r=8;
svg! "0 0 100 40" {
  circle! 20 20 $r fill=#197b92;
  text! 40 24 {|VELA|}
}
```

结构化文档展开后恰有一个 SVG 命名空间的 `svg` 根元素。根外可放处理指令、XML 注释和仅含空格、制表符、回车或换行的文本。

另一种文档形式是版本声明后仅有 `raw-svg! "整份文档";`。它要求一个双引号或三双引号字符串，不解析内部结构。

文件顶层、元素的普通子块和宏体是视觉上下文，可以混写计算语句与节点。函数体是计算上下文。分支、循环和内层块继承所在的上下文。只有实际执行到的视觉语句才会产生节点，循环每次迭代和宏每次调用的结果都插入当前位置。

词法单元之间可放空白、`//` 行注释或 `/* … */` 块注释。源码注释不产生 XML 节点。语句按文法显式写分号。函数和宏声明的结束花括号后可附一个分号。

## 2 SVG 结构与值

### 2.1 元素头

`tag attr=value;` 表示叶节点，`tag attr=value { … }` 表示有子节点的元素，`tag attr=value {|…|}` 表示内容为原文的元素（见第 2.3 节）。元素和属性采用 XML 名称，保留的 SVG 动画元素见第 2.5 节。在视觉语句起点，关键字、函数调用和赋值等会进入计算语法。给有歧义的 XML 名称加双引号，如 `"function" "class"=item;`。独立的计算表达式可以加括号。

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
| `use`、`textPath` | `href` |
| `stop` | `offset stop-color` |
| `linearGradient` | `x1 y1 x2 y2` |
| `radialGradient` | `cx cy r` |

### 2.2 字面量与计算插入

- 裸值仅含 ASCII 字母、数字或 `-+_./:#%@`。`#197b92`、`2.5s`、`http://example.org` 均按原文写入。以注释起始符或 `...` 开头的值须加引号。
- 双引号字符串按 JSON 解码。三双引号字符串保留内部原文，遇到下一组三双引号结束。两者内部的 `$` 均为普通字符。
- 计算插入占据一个完整值。`$name` 后可紧接任意多个 `.key` 或 `[expr]`，如 `$points[i+1].x` 等价于 `$(points[i+1].x)`。调用函数、使用可选链或对结果做运算时写 `$(expr)`。`$` 后须紧接标识符或左括号。空格结束读取，例如 `$p.x .5` 是两个字段。
- 普通字段的结果限字符串或有限数。数组和矩阵的适用字段见第 2.4 和 9 节。数值转成 JavaScript 十进制文本。`r=1+2` 写入 `1+2`，`r=$(1+2)` 写入 `3`。保留 `.10`、`-0.00`、单位或路径的原始拼写时用字面量。
- `image` 和 `feImage` 的 `href=$data` 可接收[图片字节](#113-图片字节)，输出 Base64 数据 URI。字符串 `href` 原样保留。
- `...` 后的写法与 `$` 相同，如 `...$pen`、`...$theme.panel`、`...$(expr)`，将普通对象的自有字段展开为属性。每个键须是合法 QName，每个值遵循插入规则。`undefined` 不表示省略，需先移除该键。

元素或指令头中的表达式从左到右各求值一次，包括结果随后被覆盖的表达式。编译器在读取字段时立即固定静态值，之后修改数组或对象不会改变已读取的值。

具名字段和展开项按同一顺序处理。名称完全相同的字段保留首次出现的顺序，采用最后一次赋值及其源码位置。例如 `g! ...$({stroke:"red",fill:"none"}) stroke=blue;` 输出 `<g stroke="blue" fill="none"/>`。未给出的图形属性保持缺省。

编译器按最终值检查字段格式、取值范围和字段间的约束。涉及整个网格或投影的错误可能指向图元或相机。

即使字段随后被覆盖，表达式出错、超出预算、展开项或名称非法、SVG 插入值非法仍会报错。普通 SVG 属性在插入时就需要字符串或有限数值。与位置参数冲突、重复声明命名空间、不同前缀指向同一 XML 属性也会报错（见第 3 节）。

### 2.3 文本、转义与特殊节点

文本和属性内容按实际字符书写，序列化器负责 XML 转义。VELA 语句之间的缩进不产生文本节点。用 `characters! " ";` 显式写出一个空格。混合内容中的前后空白和各类节点的相对次序都会保留。

**原文块** `{|…|}` 可以替代元素的整个子块，生成一个普通的 `characters!` 节点。空原文块 `{||}` 也生成一个空文本节点。块内保留所有空白、引号、反斜杠、注释、花括号和美元符号。VELA 不解析块内内容，也不执行插值。输出时仍按 XML 规则转义，因此块内的 `<circle/>` 是文本。需要计算文本或混排子元素时，在普通子块内使用 `characters! $value;`。

遇到第一个完整的 `|}` 即结束原文块，即使它位于字符串或注释中。若正文含有该序列，可用 `{=|…|=}`、`{==|…|==}` 等形式。两端的等号数量须相同，分隔符内部不能插入空白。原文块不嵌套，末尾不加分号。

```vela
vela! 0.9;
svg! {
  style! {|.label { fill: navy; }|}
  script! {=|const marker = "|}";|=}
  text! 5 20 "class"=label {
    characters! "Hello ";
    tspan! font-weight=bold {|VELA|}
    characters! "!";
  }
}
```

| 节点 | 规则 |
| --- | --- |
| `characters! value;` | 普通文本。根外只允许 XML 空白 |
| `cdata! value;` | CDATA 只能位于元素内，不能含 `]]>` |
| `comment! value;` | XML 注释不能含 `--` 或以 `-` 结尾 |
| `pi! target value;` | 处理指令的目标是静态 XML 名称，不能是任意大小写的 `xml`，数据不能含 `?>` |

结构化内容遵循 XML 1.0 字符范围。CDATA、注释和处理指令的数据不能含回车。`style`、`script` 等元素可用原文块，也可在普通子块内使用 `text!` 或 `cdata!`。输出的 CSS 和 JavaScript 由浏览器解释。

### 2.4 动画与数组

**按观察时刻求值**

同一帧中的表达式读取同一个只读的 `time`（秒）。文件顶层可声明一次 `duration! 4s;`，用正的有限秒数、`s` 或 `ms` 设置默认播放时长。时长可以依赖实例参数，在实例确定后固定。指定时刻取帧无需声明时长，也不受播放区间限制。帧率只决定取样时刻。

```vela
vela! 0.9;
duration! 4s;
const cycle=timeline(time,{duration:2,loop:true});
const x=keyframes(cycle.progress,[[0,20],[.5,100],[1,20]],{easing:"ease-in-out"});
const pose=translate(x,30)*rotate(360*cycle.progress);
svg! "0 0 120 60" {
  rect! -10 -5 20 10 transform=$pose fill=teal;
}
```

`timeline(source,duration)` 等价于 `timeline(source,{begin:0,duration,loop:false})`。输入和起点是有限秒数，允许负值。周期为正的有限秒数。返回的只读对象含局部秒数 `time`、进度 `progress`、从 0 起的周期编号 `iteration` 和布尔值 `active`。起点前前三项为 0。单次播放在 `[begin,begin+duration)` 内有效，结束后保持终值和进度 1，编号始终为 0。循环从起点起一直有效，每到新周期编号加一，局部时间与进度归零。用 `if (cycle.active) { … }` 控制可见性。

`keyframes(t,[[时刻,值],…],options?)` 接受至少一个关键帧，时刻有限且非递减，与 `t` 使用同一坐标。范围外保持两端值。多个关键帧具有相同时刻时，前一段趋近该组首值，到达该时刻即采用该组末值。

- 默认 `mode:"linear"`。数值和等维向量按分量插值，颜色在预乘透明度的 sRGB 空间插值。路径字符串或 `Path2D` 的命令、相对或绝对坐标形式以及弧标志均一致时，对几何参数插值。其他结构离散切换。
- `easing` 对每个非零区间单独生效，可用 `"linear"`、`"ease-in"`、`"ease-out"`、`"ease-in-out"`、三次贝塞尔控制点 `[x1,y1,x2,y2]`（两个 x 均在 [0,1] 内）或纯函数。纯函数在 [0,1] 内返回有限数，端点分别返回 0 和 1。
- `mode:"discrete"` 保持当前值至下个关键时刻，不能同时设置 `easing`。

**数组属性**

下列 SVG 字段可在位置参数、具名属性和展开项中接收数组。直接计算当前值即可，例如 `points=$(keyframes(time,keys))`。

| 元素 | 字段 | 输入及输出 |
| --- | --- | --- |
| 支持该属性的 SVG 元素 | `viewBox` | 四元数组 `[x,y,width,height]`，宽高非负 |
| 同上 | `stroke-dasharray` | 非负长度列表，如 `[4,2,"1%"]` |
| 同上 | `transform`、`gradientTransform`、`patternTransform` | 六元数组 `[a,b,c,d,e,f]` 或二维仿射矩阵，输出 `matrix(...)` |
| `text`、`tspan` | `x`、`y`、`dx`、`dy`、`rotate` | 逐字长度列表，`rotate` 为角度数值列表。 |
| `feColorMatrix` | `values` | `type=matrix` 或省略类型时用 4 行 5 列或 20 个数。`saturate`、`hueRotate` 用一个数。`luminanceToAlpha` 忽略该属性 |
| `feConvolveMatrix` | `order`、`kernelMatrix` | `order` 为宽、高，单值表示正方形，默认 3×3。核矩阵用高×宽的二维数组或等长的一维数组 |
| `polygon`、`polyline` | `points` | `[[0,0],[5,8],[10,0]]` 或 `[0,0,5,8,10,0]` 写为 `0 0 5 8 10 0` |

数组不能为空。列表以空格分隔，滤镜矩阵按行展开。数值字段接收有限数或表示单个数值的字符串，长度可带单位。字段求值时固定数组内容。其他属性需显式格式化。

### 2.5 动画交付

图形属性接收观察时刻的值。可写 `transform=$(rotate(90*time))`，也可调用函数 `transform=$(pose(time))`。结构化 VELA 拒绝把回调当作属性值，也禁止直接书写时钟驱动的 `animate` 和 `animateColor`、`animateTransform`、`animateMotion`、`mpath`、`discard`。已有的 SVG 动画可通过 `import-svg` 整份保留。

- 单帧 SVG 用 `export --start` 指定时刻，如 `--start 0` 取首帧。
- 省略 `--start` 导出完整 SVG。编译器优先生成精确的数值和旋转轨道。对其余有时长的运动，编译器在多个时刻执行程序，对变化的二维属性生成矢量关键帧。相邻采样间的相容几何可插值。路径结构改变只在相关区间切换。若相邻图形能确定共享顶点的对应关系，这些顶点可持续移动到切换时刻。遮挡导致的显隐仍离散切换。短于采样间隔的变化可能遗漏。
- `duration! 4s repeatCount=indefinite;` 让独立 SVG 每四秒重播。默认播放一次并保持终态。观察时刻仍是绝对秒数。采样无法表达动画时报告 `E_EXPORT_UNSUPPORTED`。MP4 按指定帧率逐帧求值。
- 点击事件可写在目标元素内，如 `animate! cx from=1 to=9 dur=2s begin=click;` 或 `set! attributeName=fill to=red begin=button.click dur=1s;`。数值动画默认结束后恢复原值，可加 `fill=freeze`。事件字段限字面量。单帧与原生场景没有点击事件，忽略这些元素及明确要求 SVG 1.1 Script 或 Animation 特性的脚本与样式。

## 3 名称、命名空间与引用

### 3.1 XML 名称

元素名和属性名采用 XML QName。带前缀的名称由前缀和局部名组成，两者用一个 `:` 分隔。名称按命名空间 URI 和局部名的组合比较。两个前缀指向同一 URI 时，同局部名的属性仍会冲突。

同一个元素头里的 `xmlns` 声明同时作用于本元素和后代，与声明在头中的位置无关。先绑定所有声明，再解析名称。无前缀普通属性的命名空间为空。只有 SVG 命名空间中的对应元素才能使用位置参数。

根作用域预定义 `xml`。无前缀的 `svg` 根未显式声明默认命名空间时，补入 `xmlns="http://www.w3.org/2000/svg"`。带前缀的根不会自动设置子元素的默认命名空间。前缀必须已绑定，同一元素头不能重复声明同一前缀。`xmlns=""` 清除默认命名空间。带前缀的绑定不能使用空 URI。`xml` 和 `xmlns` 遵守 XML 保留绑定规则。

宏在声明处捕获 XML 作用域，顶层宏的默认命名空间是 SVG。调用处的绑定不同时，展开节点按需补局部声明，保留原前缀。属性包的键在使用它的元素头中解析。

### 3.2 ID 与本地引用

`g` 的子元素使用局部坐标，共享组变换。给 `g` 命名后，子元素的 ID 也有了局部作用域。例如同一个宏可以在 `g id=rear` 和 `g id=front` 里各画一个 `circle 0 0 6 id=hub;`。后轮组内用 `#hub` 引用本组的圆，组外用 `#rear.hub`，验证时写 `@rear.hub`，定位时写 `--id rear.hub`。重名时导出的 SVG ID 为 `rear--hub`。全局唯一的 ID 在具名组内也保留原名。局部引用和样式选择器跟随 ID 改名。参见[接力灯示例](../examples/verification/relay.vela)。

引用从最近的命名组逐层向外查找，直到根节点。其他位置的短名只有在唯一时才能使用。同一层中，字面 ID 优先于点分路径。匿名组沿用外层 ID 作用域。宏在调用处展开。

编译器登记 `id` 和 `xml:id`，识别 `href="#id"`、`xlink:href`、常见绘制属性及样式中的 `url(#id)`，以及 SVG `begin`、`end` 中的常见 SMIL 时间引用。尚未见到定义时先记为待解析，定义出现后解除。文档结束时统一报告重复 ID 和未解析引用。形如 `#svgView(viewBox(0,0,50,50))` 的 SVG 视图说明无需同名 ID。静态检查不加载外部资源，也不推算脚本动态构造的引用。

## 4 数据与表达式

### 4.1 基本值

- 数值采用 IEEE 754 binary64。支持十进制、科学计数法、`0x`、`0b`、`0o` 前缀和数字间的单个下划线，如 `0xff_80_00`。`NaN`、`Infinity` 和 `-Infinity` 可以参与计算。`0.1+0.2` 转成字符串为 `"0.30000000000000004"`。
- 时间字面量在表达式中按秒求值。十进制数后紧接小写 `s` 或 `ms`，结果须有限。例如 `pulse(4.8s)` 传入数值 `4.8`，`1s + 250ms` 得到 `1.25`。SVG 裸属性 `dur=250ms` 和字符串 `"250ms"` 保留原文。
- 表达式中的十进制字面量可紧跟 `hz`、`amp` 或 `db`，不区分大小写，无需导入。结果是普通数值。`440hz` 为 440，`.5amp` 为 0.5，`db` 把带符号的分贝值换算成振幅倍率。`-6db` 等于 `10**(-6/20)`，约为 0.501。`-(6db)` 是对倍率取负，`1-6db` 是减法。字面量和换算结果都须有限。字符串和 SVG 裸属性保留原文。
- 计算字符串可用单引号或双引号，支持常见反斜杠转义及 `\xHH`、`\uHHHH`、`\u{码点}`。反引号模板可跨行，用 `${expr}` 插值。字符串的 `length`、下标、切片和匹配位置按 UTF-16 码元计算，越界读取为 `undefined`。迭代按 Unicode 码点进行，因此 `"a😀".length` 为 3，`Array.from("a😀").length` 为 2。
- 布尔值为 `true` 和 `false`。`null` 和 `undefined` 是不同的空值。条件判断中，空值、`false`、正负零、`NaN` 和空字符串为假，其余值为真，包括空数组和空对象。
- 严格相等要求类型相同。对象、数组、集合和函数按引用比较。`NaN` 与自身不相等，正负零相等。`includes`、Map 的键和 Set 的值采用 SameValueZero，额外将两个 `NaN` 视为相同。

#### 对象身份

`&obj` 返回不可变的逻辑身份。对象、数组、TypedArray、闭包、片段、图元构造结果和库对象都可取身份。别名共享身份，修改字段不改变身份，独立构造的相同内容有不同身份。基础值没有身份。身份可传递，用 `==`、`!=` 比较，不能算术运算或直接写成 SVG 属性。`(&obj).child("1")` 和 `(&obj).child(1)` 不同。参数限字符串或安全整数。中缀 `&` 和 `&&` 保持原义。

同一已链接程序按调用路径、构造位置和出现次序分配身份。结构稳定时，乱序观察各帧所得身份一致。重建或重载程序不承诺相同身份。按新顺序重建列表时，自动身份跟随构造位置。要让关联跟随数据，请从稳定父对象派生，例如 `const id=(&catalog).child(item.code);`。

### 4.2 数组和对象

数组 `[a,b]` 从零开始，`xs.length` 是项数。只支持密集数组。可覆盖已有项或写入恰好等于长度的下标，越界读取为 `undefined`。数组字面量不允许空位，不能跳跃追加、写负下标、修改 `length`、增加命名字段或用 `delete` 留下空位。`splice` 等原地方法移除项时会移动后续元素。

普通对象包含字符串键的数据字段。`o.name` 和 `o["stroke-width"]` 读写字段，缺失时返回 `undefined`。对象字面量可用标识符、字符串、数值、计算属性名 `[expr]` 和同名字段简写 `{x}`。每项先求键、转成字符串，再求值。后写的同名字段覆盖前值。禁止使用 `__proto__`。

对象枚举时，规范的数组索引键（`0` 至 `4294967294` 的十进制表示，无多余前导零）按数值升序排在最前，其余字符串键按首次插入顺序排列。`Object.keys` 等返回的键都是字符串。

`[...xs,x]` 依次取出可迭代项，`{...base,[key]:value}` 复制自有可枚举字段并覆盖同名键。两种展开都是浅复制，嵌套对象仍共享引用。对象展开忽略空值，普通数组、类型化数组和字符串按索引键展开。Map 和 Set 的内容须通过迭代读取。

### 4.3 集合与迭代

`new Map(pairs)` 按键存值，`new Set(values)` 按值去重。两者按插入顺序遍历。更新已有键不改变顺序，删除后重新添加会排到末尾。迭代和 `forEach` 跳过尚未访问就被删除的条目，结束前新增的条目仍会被访问。

`for...of`、数组解构、数组展开、实参展开和接受可迭代值的 API 可以消费以下内置值。

| 输入 | 依次产生 |
| --- | --- |
| 数组 | 从下标 0 开始的值，每步读取当前长度和当前项 |
| [类型化数组](#114-类型化数组) | 按下标顺序读取的数值 |
| 字符串 | 各码点对应的字符串 |
| Map | `[key,value]` |
| Set | 去重后的值 |
| 内置迭代器 | 从当前位置开始的剩余项，耗尽后不会重新开始 |

### 4.4 运算与求值顺序

| 从高到低 | 运算 |
| --- | --- |
| 访问、调用、后缀更新 | `.key`、`[expr]`、`(args)`、`?.key`、`?.[expr]`、`?.(args)`、`++`、`--` |
| 前缀 | `&`、`typeof`、`!`、`~`、`+`、`-`、`++`、`--` |
| 幂 | `**`，右结合，左侧一元表达式须加括号 |
| 乘除与余数 | `* / %` |
| 加减与字符串连接 | `+ -` |
| 移位 | `<< >> >>>` |
| 关系 | `< <= > >=` |
| 相等 | `=== !== !=`，身份比较还可用 `==` |
| 按位与、异或、或 | `&` 高于 `^`，`^` 高于 `\|` |
| 短路运算 | `&&` 高于 `\|\|`。`??` 与这两者混用时必须加括号 |
| 条件 | `condition ? yes : no` |
| 赋值 | `= += -= *= /= %= **= <<= >>= >>>= &= ^= \|= &&= \|\|= ??=`，右结合 |

位运算把操作数截断到 32 位，移位量只使用低 5 位，`>>>` 作无符号右移。`?.` 遇到 `null` 或 `undefined` 时跳过连续链的剩余部分并返回 `undefined`，包括跳过下标和实参的求值。括号可以结束链。`??` 只在左值为 `null` 或 `undefined` 时求右值，保留 `0`、`false` 和空串。逻辑赋值只在相应运算会求右值时写入目标。

`typeof expr` 返回 `"undefined"`、`"boolean"`、`"number"`、`"string"`、`"function"` 或 `"object"`。`null`、普通数组、类型化数组、集合、矩阵、路径对象、`Bytes`、`Math` 和 `JSON` 属于 `"object"`。对未声明的标识符使用 `typeof` 得到 `"undefined"`。已声明但尚未初始化的绑定仍报 `E_UNINITIALIZED`。成员访问和调用中的错误照常报告。宏不能作为值使用。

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

条件和循环体可以是单条语句或花括号包围的块。例如循环内可写 `if (x) continue;`，绘图时可写 `for (const p of points) circle $p.x $p.y 4;`。多条语句或声明（`let`、`const`、函数或宏）需要块。`else` 与最近尚未匹配的 `if` 配对。

`while` 先判断条件，`do { … } while (test);` 先执行一次。普通 `for` 依次执行初始化、条件判断、循环体和更新，省略条件表示恒真。更新部分可用逗号分隔多个表达式，按从左到右执行，如 `for(let i=0,j=n-1;i<j;i++,j--){…}`。`for...of` 只允许一个无初始值的声明模式，每次将下一项绑定到该模式。普通 `for` 的 `let` 循环变量和 `for...of` 绑定按迭代分离，闭包能捕获各次迭代的值。

`switch` 依次用严格相等匹配 `case`。命中后从该处连续执行，直到跳转或块结束。未命中时从可选且唯一的 `default` 开始。所有分支共享一个块作用域。

`break` 退出最近的循环或 `switch`。`continue` 进入最近循环的更新、取下一项或条件判断阶段。两者都不能跨函数或宏。

### 5.4 随机序列

固定构造中的函数、宏与回调按执行顺序共享伪随机序列。观察输入控制的分支、短路右侧和循环迭代按调用位置与实例分流，退出后恢复外层序列。只有实际调用 `Math.random()` 才取样。重复观察或改变观察顺序不会推进随机序列。

- `seed! 42;` 将序列重置到种子 42 的起点。插入种子时，如 `seed! $config.seed;` 或 `seed! $(expr);`，先在当前状态下计算种子，再重置序列。种子必须是 0 至 9007199254740991 之间的整数。
- `seed!;` 回到本次编译的初始种子。若调用方指定了种子，就用该值作为初始种子。否则，在首次取样前执行的第一条带参 `seed!` 确定初始种子。两者均未指定时，每次独立编译在首次取样时选择新的 53 位种子。同一已准备程序的重放和各帧共用该种子。传入记录的种子即可复现，显式传入 0 也有效。
- `seed!` 是编译期语句，可在顶层、元素、函数或宏中执行。它不生成 XML 节点。重置后的状态在离开代码块时保留。采样期间的重置只影响[当前声音事件](#102-波形采样)。相同算法和种子产生相同序列，重置不返还执行预算。

下面两行圆点的横坐标和半径逐项相同。每次调用宏都从同一位置开始取样。

```vela
vela! 0.9;
macro row(y) {
  seed! 42;
  for (let i=0;i<8;i++) {
    const x=10+i*20+Math.random()*6,r=2+Math.random()*5;
    circle! $x $y $r fill=#197b92;
  }
}
svg! "0 0 166 60" { row(15); row(45); }
```

## 6 函数与宏

函数计算并返回数据，可以接收和返回函数。回调遵守同一规则，`forEach` 回调也不能直接输出节点或声音事件。宏在视觉上下文中作为语句调用，原位展开零个或多个节点，也可只生成声音事件。宏可接收计算函数、相互组合和递归，须在声明执行后调用，不能作为值传递。

```vela
vela! 0.9;
const ink={stroke:"#145764","stroke-width":2};
function angle(i,n) { return i*360/n; }
macro ticks(n) {
  for (let i=0;i<n;i++) {
    line! 0 90 0 $(i%5===0?78:85) ...$ink transform=$(`rotate(${angle(i,n)})`);
  }
}
svg! "-100 -100 200 200" { ticks(60); }
```

函数可用声明、函数表达式或箭头函数，如 `function(x){return x*x;}`、`x=>x*x`、`(x,i)=>{return x+i;}`。闭包读取定义环境中绑定的当前值。函数的 `return` 表达式须从同一行开始。无返回值时结果为 `undefined`。宏只能用 `return;` 提前结束。

函数、方法和宏的实参从左到右各求值一次。`f(0,...xs,1,...ys)` 在每个展开项出现时立即取出对应的值。每次调用独立绑定参数。

形参和解构模式从左到右初始化。只有缺失或值为 `undefined` 时才计算默认值，可读取已经初始化的参数。`null`、`false` 和 `0` 均原样保留。`...rest` 将剩余实参或迭代项收集到数组中，在对象模式中收集剩余字段。剩余项必须位于末尾，不能带默认值或尾逗号。

```vela
vela! 0.9;
macro dots({r=3,...attrs}={},...points) {
  for (const [x,y] of points) {
    circle! $x $y $r ...$attrs;
  }
}
svg! "0 0 60 60" {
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
| `sampleRate` | 只读的全局 Number，值为本次编译的[音频采样率](#102-波形采样)（Hz） |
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
vela! 0.9;
const xs=[4,255,128];
const hex=x=>x.toString(16).padStart(2,"0");
const fill="#"+xs.map(hex).join("");
svg! "0 0 100 100" {
  circle! 50 50 $(Math.max(...xs)/6) fill=$fill;
}
```

圆的半径为 `42.5`，填充色为 `#04ff80`。`padStart` 为小于 16 的通道值补上前导零。

### 7.3 数组的构造、访问和修改

除表中标注的原地操作外，数组方法本身不改写原数组。返回新数组时保留所含对象的引用。

| 调用 | 行为与返回值 |
| --- | --- |
| `Array.from(source[,fn])` | 消费可迭代值，或按类数组对象的 `length` 和数字键读取，缺项取 `undefined`。可选回调 `fn(value,index)` 的结果组成新数组。传入 `null` 或 `undefined` 报错 |
| `Array.isArray(x)` | 仅普通数组为真。类型化数组、类数组对象和迭代器为假 |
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
vela! 0.9;
const upper=[[4,18],[32,4],[60,12]];
const lower=[[4,28],[32,14],[60,22]];
const boundary=upper.concat(lower.toReversed());
svg! "0 0 64 32" {
  polygon! $(boundary.map(p=>p.join(",")).join(" ")) fill=#197b92;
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
vela! 0.9;
const key="stroke-width";
const options={fill:"navy",stroke:undefined,[key]:2};
const attrs=Object.fromEntries(
  Object.entries(options).filter(([,v])=>v!==undefined)
);
const points=[10,30,50].flatMap(x=>[10,30].map(y=>[x,y]));
svg! "0 0 60 40" {
  for (const [i,[x,y]] of points.entries()) {
    circle! $x $y $(3+i) ...$attrs;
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
vela! 0.9;
const colors=new Map(Object.entries({sea:"#197b92",sun:"#ffb247"}));
const bands=new Set(["sea","sun","sea"]);
svg! "0 0 120 40" {
  let x=0;
  for (const band of bands) {
    rect! $x 0 60 40 fill=$(colors.get(band)??"gray");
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

`translate(x,y=0)`、`rotate(angle[,cx,cy])` 和 `scale(x,y=x)` 返回不可变二维矩阵。旋转使用度数，默认绕原点。乘积从右向左作用，`translate(10,20)*rotate(90)*[1,2]` 得到 `[8,21]`。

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

输入和结果须为有限数。矩阵运算都返回新值。作为变换属性时，二维矩阵的最后一行须为 `[0,0,1]`，三维矩阵须满足第 9.3 节的可逆仿射条件。带平移的矩阵转置后可继续计算，不能直接用作仿射变换。

下面先将局部图形旋转 90°，再平移到 `(40,20)`。圆心与线段终点重合。

```vela
vela! 0.9;
const move=matrix([1,0,0,1,40,20]);
const turn=matrix([0,1,-1,0,0,0]);
const pose=move*turn;
const [x,y]=pose*[12,0];
svg! "0 0 80 48" {
  line! 0 0 12 0 transform=$pose stroke=navy;
  circle! $x $y 3 fill=teal;
}
```

画布内可调用 `getLocalMatrix()` 读取当前所在元素自身的变换，`getCTM()` 读取从该元素到画布或三维世界的累计变换。当前元素没有变换时，局部矩阵为单位矩阵。元素头求值期间查询的是父级，进入子块后才包含本元素。宏按调用处所在的层级查询。

- 二维查询只组合沿途的 SVG `transform`，不计算 CSS、视口布局、或浏览器屏幕坐标。二维贴图内容独立计算。
- 三维查询包含当前空间中的三维变换。要投影局部点，可写 `d3.project(view,[1,2,3])`。
- 两个查询都读取当前观察时刻已求值的变换，不会重新计算父级表达式。

### 7.9 路径长度与弧长采样

`new Path2D(d)` 接受 SVG 路径字符串或 `[{type:"M",values:[0,0]},…]` 命令数组。支持 M L H V C S Q T A Z 及其相对形式。构造时固定几何信息，首次测长时建立共享索引。可直接将对象交给 `path $p` 或作为 `keyframes` 的关键值。

- `p.getPathData()` 返回独立的命令数组。保留相对命令和子路径，展开省略的重复命令。修改副本后用 `new Path2D(data)` 构造新路径。
- `p.mapPoints((x,y)=>[x,y+2])` 用绝对坐标映射端点和控制点，返回新路径。先将 H/V、S/T 展开为 L、C/Q，保留 M/Z。回调须返回两个有限数。含 A 的路径请用命令数组编辑，避免将半径或标志当成坐标。
- `p.getTotalLength()` 返回局部坐标中的总长度。闭合边计入长度，移动命令不计入。曲线使用数值积分。不受元素的 `pathLength`、描边或外部变换影响。
- `p.getPointAtLength(s)` 返回沿路径前进 s 个单位处的 `{x,y}`。有限距离限制在零到总长度之间。距离为零时取首个移动点，正距离恰好落在子路径交界时取前一段的终点。空路径长度为零，在空路径上取点会报错。

下面的圆点按弧长等距排列，矩形沿同一条路径运动。

```vela
vela! 0.9;
duration! 3s;
const d="M10 60 C50 -10 110 110 150 40";
const curve=new Path2D(d), length=curve.getTotalLength();
function pose(t) {
  const {x,y}=curve.getPointAtLength(t*length);
  return [1,0,0,1,x,y];
}
svg! $([0,0,160,100]) {
  path! $d fill=none stroke=teal stroke-dasharray=$([4,2]);
  for(let i=0;i<=10;i++) {
    circle! 0 0 2 fill=teal transform=$(pose(i/10));
  }
  rect! -4 -4 8 8 fill=coral transform=$(pose(timeline(time,3).progress));
}
```

## 8 JavaScript 兼容边界

编译期支持的语法和内置成员以上文为准。下表列出常见差异。写入 SVG 的字面脚本仍使用浏览器提供的 JavaScript 环境。

| JavaScript 写法 | VELA 编译期限制与可用写法 |
| --- | --- |
| `var`、自动插入分号 | 使用 `let`、`const` 和显式分号，如 `const x=10,y=20;` |
| `for...in` | 遍历对象用 `for (const [k,v] of Object.entries(o)) { … }` |
| 宽松相等、`instanceof` | 使用 `===`、`!==`、`Array.isArray`、`Number.isFinite` 等。读取可选配置可用 `theme?.stroke?.width??2` |
| BigInt、稀疏数组、`delete` 运算符 | 数值和数组遵循第 4 节。集合可调用 `delete(k)` |
| 类、`this`、存取器、原型、自定义构造器 | 使用普通对象和闭包。`new` 只允许直接构造内置 Map、Set 和 Path2D |
| `Symbol.iterator`、生成器、自定义迭代协议 | 仅支持第 4 节的内置可迭代值和迭代器，带 `next` 字段的普通对象不可迭代 |
| `thisArg`、将宏用作回调 | 回调通过参数或闭包访问数据。生成节点时在视觉块中使用 `for...of` 调用宏 |
| 正则表达式 | `split`、`replace`、`replaceAll` 按字面字符串匹配 |
| `try/catch`、`throw`、`async/await` | 无对应语法。编译诊断由调用方处理 |
| `Date`、`eval`、浏览器文档树、文件和网络接口 | VELA 无对应全局对象。`std:image` 可读取项目图片，`std:audio` 可读取 WAV 录音 |

## 9 三维空间

导入 `std:3d` 构造几何记录并投影为普通片段。语言核心按普通库的方式解析这个命名空间。

### 9.1 作用域和继承

场景接收显式相机和有序子项数组。可以在组内发射结果片段。重复传入视图即可复用相机，也可以展开对象生成新视图。前一次提交不会选择下一次投影使用的相机。

```vela
vela! 0.9;
import * as d3 from "std:3d";
const view={eye:[0,0,10],fx:100,fy:100,cx:50,cy:50};
svg! "0 0 100 100" {
  d3.scene! camera=$view {
    d3.point! $({x:1,y:0,z:0,r:3,fill:"red"});
    d3.point! $({x:-1,y:1,z:0,r:3,fill:"blue"});
  }
}
```

### 9.2 坐标系、外参与内参

世界坐标系为右手系，Y 向上。空间数值为绝对值不超过 `1e24` 的有限数，长度不带单位。指令的数值和向量可用计算插入（第 2.2 节）。向量接受数组或以空白、逗号分隔的字符串。

默认相机在 `(0,0,10)`，看向原点，竖直视场角为 60°。设根 `viewBox` 为 `x y W H`，默认主点为 `(x + W/2, y + H/2)`，默认透视焦距为 `fx = fy = H / (2 tan 30°)`。没有 `viewBox` 时以 `(0,0)` 为原点，分别读取无单位或带 px 的宽高。无法确定的宽、高分别按 300、150 计算内参。推定的宽高不写入 SVG，也不作为额外裁剪边界。

| 相机字段 | 含义 |
| --- | --- |
| `eye, target, up, near, far` | 相机位置 E 和目标 T。`up="0 1 0"`、`near=0.01`、`far=1e9` 为默认值。要求 E 与 T 不重合，up 非零且不与视线平行，`1e-15 ≤ near < far` |
| `fx, fy, cx, cy` | 针孔透视投影。`fx fy` 为正焦距，`cx cy` 为主点，均用根画布用户坐标。可在参数前显式写 `perspective` |
| `mode:"ortho"` | 正交投影。正数 fx 和 fy 表示每单位世界距离对应的画布长度。 |
| `light, ambient` | 从表面指向光源的非零世界方向。环境光比例取 0 到 1 |
| `orbit` | 相机绕穿过 T 的 up 轴旋转指定角度，单位为度，按右手定则 |

设 `F = normalize(T − E)`，`R = normalize(F × up)`，`U = R × F`。对世界坐标 P，取 `P − E` 在 R、U、F 上的点积为 X、Y、D。D 为朝前的正深度。令透视模式 `k = 1/D`、正交模式 `k = 1`。成像位置为 `u = cx + fx·X·k`、`v = cy − fy·Y·k`，纵向翻转与 SVG 坐标一致。

线与面先在相机坐标中裁剪，再做透视除法。裁剪范围包含近远面和根 `viewBox` 的四个侧面。没有 `viewBox` 时使用明确给出的数值或 px 宽高，两者都无法确定时仅裁剪近远面。结果坐标输出至小数点后最多六位。投影后零长度线段和零面积面不绘制。

### 9.3 几何、变换与样式

几何记录使用下表的字段。将 `kind` 设为图元名称，或直接调用 `d3.point(p)` 等构造函数。

| 图元 | 记录字段 | 含义 |
| --- | --- | --- |
| `line` | `x1 y1 z1 x2 y2 z2` | 两个端点 |
| `polyline`、`polygon` | `points` | XYZ 三元组数组、扁平数列或坐标字符串。折线可不共面。多边形自动闭合 |
| `mesh` | `vertices faces` | XYZ 点列和从 0 开始的索引面数组，详见第 9.4 节。使用 `uv` 时子块包含二维 SVG，详见第 9.8 节 |
| `rect` | `x y z width height` | 局部 XY 平面上沿正 X、正 Y 延伸的矩形，宽高为正 |
| `plane` | `x y z width height` | 同 `rect` 的不透明矩形，子块包含二维 SVG，详见第 9.7 节 |
| `circle`、`ellipse` | `cx cy cz r`、`cx cy cz rx ry` | 局部 XY 平面中的圆或椭圆，半径为正。默认优先解析投影。显式指定 `segments` 时按等角度取点构成多边形，取值为 3 到 4096 的整数 |
| `point` | `x y z` | 以投影点为圆心的标记。`r` 为正的画布半径，默认 2 |
| `text` | `x y z` | 朝向屏幕的标签，字号使用画布单位。支持原文块，也可在普通子块内使用计算语句和 `text!` |

变换可写在组或图元上，例如 `transform="translate(1 2 0) rotateY(35) scale(2)"`。支持 `translate(x y z)`、`rotateX(deg)`、`rotateY(deg)`、`rotateZ(deg)` 和非零 `scale(s)`、`scale(sx sy sz)`。角度为度。先应用最右变换，再向左，子变换先于父变换。投影后不保留三维变换字符串。

三维 `transform` 也接受 16 个数的列主序数组、三维矩阵对象，或在变换列表中使用 `matrix3d(...)`。矩阵须可逆，最后一行须为 `0 0 0 1`。透视由相机与内参决定。三维变换可以包含错切和镜像。

可将共用样式和变换展开到各个子项中。参见[轨道示例](../examples/orbit.vela)。

#### 圆和椭圆的投影

正交和透视投影均支持解析椭圆。投影使用变换后的中心和两条半轴，包含倾斜平面造成的透视偏移。静态、完整的轮廓可直接输出为 SVG `circle` 或 `ellipse`。引用渐变等绘制资源时，使用路径中的椭圆弧命令 `A`，以保留绘制资源的坐标系。

仅描边的圆和椭圆可与视锥、遮挡面及深度交线求交。编译器按可见角度区间输出椭圆弧。每段可见轮廓单独起笔，裁剪线和遮挡边界不描线。

以下情况使用 64 段多边形作为备用几何。

- 投影退化、穿过相机平面、数值不稳定或短半轴在输出精度下为零。
- 填充面需要裁剪，或其投影包围盒与同一空间内的其他图元相交。绘制和消隐使用同一组顶点。
- 使用虚线、图元 `class` 或根 `svg` 上的 `class`、`style`，需要保留折线的起点和样式。

### 9.4 网格消隐和光照

```vela
vela! 0.9;
import * as d3 from "std:3d";
svg! "0 0 300 240" {
  const view={eye:[4,3,8],fx:360,fy:360,light:[1,3,2],ambient:.35};
  d3.scene! camera=$view {
    emit! $(d3.mesh(d3.box(2,2,2),{fill:"#197b92",stroke:"white"}));
  }
}
```

`mesh` 各字段可混用普通数组和 [类型化数组](#114-类型化数组)。`vertices`（XYZ 三元组）和 `uv`（每个顶点一对坐标）用浮点数。`faces`（每个三角形三个索引）、`edges`（索引对）和 `groups`（每个面一个组号）用无符号整数。

每个面至少含三个互异的有效整数索引，末尾不重复首点。参与遮挡的面需为共面凸多边形。网格整体可以凹陷、开口、带孔或与其他网格相交。单个凹面或非平面四边形须先拆成三角形。

默认描边范围包括所有面的边，也包括三角剖分产生的对角线。`edges` 可显式指定要描的边，每个索引对必须对应 `faces` 中某个面的相邻顶点，首尾也算相邻。共享索引的无向边只描一次。`edges` 不改变面或遮挡关系。例如 `mesh $V $([[0,1,2],[0,2,3]]) edges=$([[0,1],[1,2],[2,3],[3,0]]) stroke=navy;` 只描四周，省去对角线 `[0,2]`。

| `mesh` 模式 | 可见结果 |
| --- | --- |
| `mode=solid`，默认 | 绘制可见填充和显式描边。无贴图时面默认黑色。`fill=none` 时保留遮挡，按消隐线框绘制 |
| `mode=hidden` | 隐去填色，保留遮挡。默认只绘制可见边，`stroke=currentColor` |
| `mode=wireframe` | 忽略该网格的面，仅绘制边。边仍可被同一块的其他遮挡面遮住 |

`rect`、`polygon`、`circle` 和 `ellipse` 设 `fill=none` 时只绘制轮廓，不遮挡其他图元。遮挡面按双面不透明处理，不支持半透明混合。样式表、渐变透明度和后续脚本不参与编译期深度计算。单方向光 `light` 要求底色为 `#rgb` 或 `#rrggbb`。按变换后的顶点绕序求单位法线 N，光源方向归一化为 L，每个 RGB 分量乘以 `ambient + (1 − ambient)·max(0, N·L)` 后舍入。反向绕序改变亮度，不会剔除该面。

消隐按投影重叠区逐段、逐面计算。透视使用 `1/D`，正交使用 `−D`，数值越大越靠前。两者均可在投影面内线性插值。相交处切分并移除隐藏片段，共面重合区域中后写的面优先。切分产生的辅助边不描线。同一图元的同色填充可合并公共边，贴图三角形保留各自的映射。填充和阴影之后依次绘制隐藏线、可见线、锚点未被遮挡的标记和文字。线条按中心线消隐，文字和标记按锚点整体判断。不同空间块之间仅按二维绘制顺序合成。

#### 轮廓与隐藏线

`contours`、`creaseAngle`、`hiddenStyle` 仅用于 `solid` 或 `hidden` 网格。这些属性和下文的 `lights`、材质、平面阴影都可直接使用，无需导入标准库。

`contours` 在可描边范围内取以下类别的并集。接受空白分隔的非空字符串或字符串数组，如 `contours="silhouette crease"`。省略时保留全部候选边。网格贴图允许在接缝两侧复制顶点，分类时位置完全相同的顶点视作同一点，贴图坐标仍各自独立。

| 类别 | 选中的边 |
| --- | --- |
| `border` | 只属于一个面的开放边界 |
| `silhouette` | 开放边界，以及相邻面投影到边的同一侧形成的视轮廓，随视角变化 |
| `crease` | 相邻面之间的折角达到 `creaseAngle` 的棱边。共面且无折角的边不选。阈值默认 30°，范围为 0 至 180 度，仅可与 `crease` 一起指定 |
| `material` | 相邻面 `groups` 索引不同的边。光照造成的色差不产生材质边界 |

指定 `hiddenStyle` 时，额外绘制候选边被遮挡的部分。例如 `hiddenStyle=$({stroke:"#678","stroke-dasharray":[3,2],"stroke-opacity":.4})`。对象字段覆盖原描边样式，可用 `stroke`、`stroke-width`、`stroke-dasharray`、`stroke-dashoffset`、`stroke-opacity`、`stroke-linecap`、`stroke-linejoin`、`opacity`、`class`、`color`、`vector-effect`。启用轮廓或隐藏线时，未指定的 `stroke` 默认为 `currentColor`。

#### 光源、材质与阴影

`lights` 接受光源对象数组。每个对象必须指定 `type`，可选 `color`（默认 `"#fff"`）和非负 `intensity`（默认 1）。光源和材质颜色使用 `#rgb` 或 `#rrggbb`。

| `type` | 专用字段与效果 |
| --- | --- |
| `"ambient"` | 均匀照亮所有朝向的面 |
| `"directional"` | `direction` 为指向光源的非零世界方向 |
| `"point"` | `position` 为世界坐标。距离为 d 时强度乘以 `max(1,d)` 的 `−decay` 次方。`decay` 非负，默认 0。与面中心重合时跳过该光源 |

有填充的面可指定 `material`。材质可以是颜色字符串或对象。`fill` 默认为图元底色。`specular` 指定高光色，也可用 0 到 1 的白色高光强度，默认 0。`shininess` 是正的高光指数，默认 32。`emissive` 指定自发光色，默认黑色。

逐面按变换后的法线着色，面中心取顶点均值，解析圆和椭圆取圆心。各光源的环境光、漫反射和高光按 RGB 分量累加。受光且朝向相机的面用半角向量 H（指向光源和相机的两个单位向量之和归一化）计算高光，强度因子为 `max(0,N·H)` 的 `shininess` 次方。最后加上自发光并限制到 0 至 255。省略光照时保留底色并加上自发光。显式 `lights=$([])` 时只有自发光。

`mesh` 可用非空数组 `materials` 代替 `material`。单个材质适用于所有面。多个材质按 `groups` 选择，省略 `groups` 时须按面序逐面提供。`groups` 的长度须等于面数，每项是从 0 开始的非负安全整数（最大 2⁵³−1），选择多个材质时不能越界。贴图拆分的三角形继承原面的组号。

`castShadow` 和 `receiveShadow` 接受布尔值，默认均为 `false`。`castShadow=true` 让遮挡面投下阴影。`receiveShadow=true` 的接收面必须是有填充的 `rect`、`polygon`、`plane` 或单面无贴图的 `solid` 网格。有接收面时每个观察时刻都需要方向光或点光源。同一图元不向自身投影。同一接收面上的阴影取并集，裁到接收面的可见区域，用不透明度 0.25 的黑色绘制一次。

```vela
vela! 0.9;
import * as d3 from "std:3d";
const lights=[{type:"ambient",intensity:.3},{type:"directional",direction:[1,3,2]}];
svg! "0 0 300 240" {
  const view={eye:[4,3,8],lights};
  const metal={fill:"#567dff",specular:.5,shininess:12};
  emit! $(d3.scene(view,[d3.mesh(d3.box(2,2,2),{material:metal})]));
}
```

#### 可见路径的整理

三维多边形允许连续重复的坐标和重复的闭合点。去重后必须至少剩下三个顶点。索引网格仍遵守面索引的互异要求。

裁剪和消隐完成后，编译器删除同一条可见路径中的连续重复点，以及位于前后两点之间的共线点。折返点和可见区间的端点保留。闭合填充轮廓也检查首尾处的共线点。普通二维 SVG 的路径数据不参与这一步。

同一网格内，只有在原始顶点索引处相接的可见边才可合并。裁剪和遮挡产生的端点不用于连接。实线默认只合并直线上的连续边。指定 `stroke-linecap=round` 且 `stroke-linejoin` 省略或为 `round` 时，允许连接转角并使用圆角接合。虚线、有类名的图元和根 `svg` 带 `class` 或 `style` 的场景保留独立网格边。

#### 可见区域与 clipId

给有填充的 `rect`、`polygon`、`circle`、`ellipse`、`plane` 或 `mode=solid` 的 `mesh` 设置 `clipId`，可将图元消隐后的可见区域导出为 SVG `clipPath`。图元仍照常绘制。`clipId` 的值为不含空白、不带 `#` 前缀的非空 ID，与文档中的其他 ID 共用第 3.2 节的引用规则。

裁剪区域在根画布坐标中随图元和遮挡物的运动更新。它合并各可见面的填充区域，保留孔洞，忽略描边、透明度和贴图内容。完全被遮挡时区域为空。将 `clip-path="url(#...)"` 用于二维内容时，内容保持自身坐标。要让图案贴合曲面，见[网格贴图](#98-网格贴图)。

```vela
vela! 0.9;
import * as d3 from "std:3d";
duration! 2s;
svg! "0 0 300 240" {
  const shape=d3.mesh(d3.box(2,2,2),{fill:"#246",clipId:"post"});
  emit! $(d3.scene({mode:"ortho",fx:48,fy:48,orbit:45*time},[shape]));
  line! 0 $(100+20*time) 300 $(100+20*time) clip-path="url(#post)" stroke=white;
}
```

### 9.5 三维运动

每次观察都可生成新视图。用 `orbit:90*time` 表示每秒旋转 90 度。

```vela
vela! 0.9;
import * as d3 from "std:3d";
duration! 4s;
svg! "0 0 300 240" {
  const view={eye:[4,3,8],orbit:90*time};
  emit! $(d3.scene(view,[d3.box(2,2,2)]));
}
```

### 9.6 编译期投影查询

用 `d3.project(view,P)` 将世界点投影到画布。显式提供视点和镜头参数，视点应包含所需的旋转。

- 深度 D 小于近裁剪距离或大于远裁剪距离时返回 `null`。两个边界上的点可投影。
- 其余点返回 `[u,v,sx,depth,sy,inView]`。`depth` 为 D，`sx=fx·k`、`sy=fy·k` 为相机横、纵方向的投影比例。返回值保留计算精度。
- 超出画布侧面时仍返回投影坐标，`inView` 为 `false`。该布尔值只检查视锥，不能判断点是否被网格遮挡。

```vela
vela! 0.9;
import * as d3 from "std:3d";
svg! "0 0 300 240" {
  const view={eye:[0,4,8],fx:240,fy:240};
  const p=d3.project(view,[2,0,0]);
  if(p && p[5]) { circle! $(p[0]) $(p[1]) 3; }
}
```

### 9.7 平面上的二维 SVG

平面纹理需要公开的二维片段绑定接口。提供方能复现下述行为之前，此类作品仍待迁移。

底板默认白色，不接受 `fill=none`。方向光只改变底板，图案保持原有配色。图案透明处露出底板。整个矩形参与深度测试，图案和底板共用可见边界，投影后超出边界的内容被裁掉。

正交投影或等深平面使用一个仿射变换。倾斜透视面使用分片仿射近似。`tolerance` 是正数，按根画布单位控制片内几何映射误差，默认 0.75。该参数不约束浏览器抗锯齿和片边混合。更小的值会增加三角形数量和 SVG 体积。

### 9.8 网格贴图

网格贴图的迁移依赖同一接口。UV 坐标和纹理映射应满足以下要求。

- `uv` 按顶点顺序给出坐标对，可用 `[[u,v],…]`、扁平数组或坐标字符串。每个顶点恰好对应一对坐标，两个分量都在 [0,1] 内。若同一空间位置在接缝两侧需要不同的 UV 坐标，可重复该顶点并分别索引。
- 贴图的 `viewBox` 默认为 `0 0 1 1`。给定 `viewBox="x y w h"` 时，`[u,v]` 对应图案中的 `(x+u*w, y+v*h)`。`[0,0]` 为左上角，`[1,1]` 为右下角。
- 每个面从首顶点开始按索引顺序拆成扇形三角形，内部新增的对角线不描边。允许镜像映射，UV 三角形不能退化。每个三角形上的图案只显示在该三角形的可见部分。

## 10 声音事件

用 `std:audio` 的 `pcm(duration,wave,channels=1,begin=0)` 将波形转换成音源。用 `sound! $source track=$i begin=$at;` 指定轨道和起音时刻。

相邻事件应将起音时刻求值一次并传给两处。例如 `const at=5ms; sound! $(pcm(5ms,s=>.5,begin:at)) begin=$at;` 在 44100 Hz 下按绝对边界 221 和 441 生成 220 帧。适配器使用 `Q(begin+duration)-Q(begin)`，Q 取最近帧，半帧向上取整。省略适配器的起点会生成 221 帧，移到第 221 帧时终点为 442。音源的其他属性不改变时钟。

`sound! $source begin=.5s;` 提交一个 PCM 音源。正整数 sampleRate 和 frames 决定时长。channels 为 1 或 2。read(start,count) 必须支持任意读取顺序并返回 count × channels 个有限的交错 Float32 样本。

```vela
vela! 0.9;
import {float32} from "std:audio";
function read(start,count) {
  const out=[];
  for(let i=0;i<count;i++) out.push(start+i===0?.25:0);
  return float32(out);
}
const source={sampleRate:48000,channels:1,frames:4800,read};
svg! { sound! $source begin=.5s; }
```

### 10.1 开始时间与持续时间

- `duration` 是有限正时长。`begin` 是有限非负的绝对开始时间，默认为零。两者都接受秒数、`s` 或 `ms`，也可通过表达式插入。
- `timeline()` 只计算局部时间，不会调度声音或改变默认开始时间。要重复事件，可在有界循环中逐个声明并指定 `begin`。
- 每次执行 `sound!` 产生一个事件，与同批次节点一起提交。`plane` 和带 `uv` 的 `mesh` 的二维子块可发声，三维几何块中不能直接发声。重复的视觉采样时刻、投影、裁剪、贴图三角形和 SVG `use` 都不会再次发声。

### 10.2 波形采样

只读全局量 `sampleRate` 表示输出采样率，单位为 Hz，默认为 48000，也可设为 44100。令 `Fs=sampleRate`，`Q(x)=floor(x×Fs+0.5)`，时间以秒计。事件占用全局帧区间 `[K,K+N)`，长度 `N` 至少为 1。

按绝对时刻量化每个边界。`K=Q(begin)`，`N=Q(begin+duration)−K`。相邻事件共用端点时，在同一采样帧衔接。

重复读取或交叠读取同一批采样帧，结果必须一致。示例参见[PCM 音源](std-audio_CN.md)。

### 10.3 混音

所有声轨共享时间轴，默认混合全部事件。选轨只影响参与混音的事件，保留所有事件的求值、采样和原始顺序。各轨长度统一到全部声音事件中的最晚结束帧，未使用的声轨为静音。峰值检查只针对选中的混音。

音轨第 0 帧对应 SVG 的 0 秒，空白区间填静音。单个数值等量送入左右声道。按事件提交顺序用 binary64 逐声道累加，单个声源可以超出 `[-1,1]`。转为最终 float32 前检查混音峰值，默认超出 `[-1,1]` 报 `E_AUDIO_CLIP`，选择 `clip=hard` 时截到边界并统计受影响的帧。WAV 导出将每个样本 `x` 量化为 `floor(x×32768+0.5)`，限制在 `[-32768,32767]`。

## 11 模块

每个文件可以从标准库和其他 `.vela` 文件静态导入具名绑定。场景入口负责输出文档。[脚本入口](usage_CN.md#脚本)遵循库的初始化规则，导出 `function main(args)`。只有 `run` 自动调用它并传入一个字符串数组。库文件通过声明提供可复用的计算、图形和声音。入口和各个库文件独立声明版本，版本号可以不同。

### 11.1 导入和导出

`lights.vela`

```vela lights.vela
vela! 0.9;
const glow="#ed943f";
export const radius=8;
export function slot(i){return 20+30*i;}
export macro lantern(x,y,r=radius){
  ellipse! $x $y $r $(r*1.2) fill=$glow opacity=$(keyframes(time,[[0,.6],[1,1],[2,.6]]));
}
```

`main.vela`

```vela main.vela
vela! 0.9;
import { lantern as lamp, slot } from lights;
duration! 2s;
svg! "0 0 100 40" {
  for(let i=0;i<3;i++){ lamp(slot(i),20); }
}
```

- `import` 紧接版本声明，先于其他顶层语句。用花括号导入文件模块时，至少列出一个名称。具名列表允许末尾逗号。`as` 指定本地名称，省略时沿用导出名。`as` 和 `from` 在其他语句中仍可作为标识符。
- 标准模块名 `stdModule` 用单引号或双引号包围，禁止转义。`import {box as cuboid} from "std:3d";` 将[三维建模标准库](std-3d_CN.md)的 `box` 绑定为 `cuboid`。`import {sine} from "std:audio";` 导入[音频标准库](std-audio_CN.md)的正弦振荡器。`import {read} from "std:image";` 导入[图片读取函数](#113-图片字节)。`import {read as readWav} from "std:audio";` 导入 [WAV 读取函数](std-audio_CN.md#导入配音)。`import {println} from "std:io";` 导入脚本输出函数。其他以 `std:` 开头的名称报错。标准模块均允许空列表，导入时不查找文件。
- `from` 后的裸标识符指定同目录的模块。`from lights` 等价于 `from "./lights.vela"`。编译器按发起导入的文件所在目录解析，不读取同名变量，也不搜索其他目录。两种写法指向同一文件时只初始化一次。
- 跨目录导入、文件名含连字符或与保留字重名时，使用带引号的相对路径，如 `from "../lib/lights.vela"` 或 `from "./night-sky.vela"`。`modulePath` 用单引号或双引号包围，禁止转义，以 `./` 或 `../` 开头，以 `.vela` 结尾，目录分隔符为 `/`。宿主限定可访问的项目范围。
- `export` 可修饰顶层 `const`、`function`、`extern function` 和 `macro`。多绑定或解构声明导出其中的全部名称。其余声明只在本文件内可见。导入名与顶层声明共享名称空间，不得重名。内层可以遮蔽导入名。
- 导入名为只读绑定，所指的数组或对象仍遵循第 4 节的引用语义。默认导入、转导出与动态导入均不在本版语法内。
- `import * as ui from panels;` 把 VELA 模块的公开值绑定到只读命名空间。标准模块同样支持，例如 `import * as d3 from "std:3d";`。可写 `ui.width`、`ui.dot(3)` 或 `ui.dot 3;`。宏仍用具名导入和语句调用。

#### 函数、片段与子项

`function Dot(x, **attrs){ fragment { circle! $x 5 1 ...$attrs; } }` 返回片段。`const f=Dot(3, fill:"red");` 只构造值，`emit! $f;` 提交已有值，`Dot! 3 fill=red;` 调用并提交一次。函数末尾无分号的表达式返回其值，带分号则丢弃。空函数和 `return;` 返回 `undefined`。缺省值仅用于省略和 `undefined`，保留 `null`。

`function Panel(children=[]){ fragment { g! { for(const f of children){ emit! $f; } } } }` 可以写作 `Panel! { Dot! 3; circle! 7 5 1; }`。调用方按书写顺序各求值一次，再收集子块，最后按形参顺序应用默认值。无块保留缺省，空块传入空数组。普通调用不提交，数据子块只忽略 `undefined`。不能重复提供 `children`，也不能通过展开传入。显式字段不得重复，展开字段按顺序覆盖。`...rest` 收集多余位置参数，`**attrs` 收集剩余具名参数。

通过 `import {assert,error} from "std:error";` 报告用户错误，例如 `error("半径无效",code:"RADIUS");`。用 `import {inspect} from "std:fragment";` 读取片段的只读快照。动态片段需要显式观察时刻。

#### 放置身份

每次声明式提交都在当前父级下创建独立实例。重复 `emit! $f;` 不改变 `&f`。可对图元、用户函数和标准库提交写 `key=`，如 `emit! $f key=left;`、`Dot! 3 key=$id;`、`circle! 7 5 1 key=right;`。只接受字符串、安全整数或身份。同级显式键重复报 `E_DUP_KEY`。同一父级内键随重排保留，换源后用新内容。不同父级可复用同一键。键不会写到 SVG，也不改变绘制顺序。见[两个圆交换前后顺序](../examples/identity/placements.vela)。

`children[i]` 仍是原值。只读的 `children.placements[i]` 记录提交时的 `sourceIdentity`（基础值为 `undefined`）和 `instanceIdentity`。`inspect(f)` 的 `sourceIdentity` 为 `&f`，快照中的绘制节点提供这两个字段。普通对象的 `key` 字段和普通具名调用 `f(key: value)` 不变。原先把 `key=` 作为普通属性传递的声明，请改用展开 `...$({key:value})` 或重命名参数，再从源码重建离线包。

### 11.2 初始化和调用

编译器先检查所有 VELA 依赖的语法和导出名，再开始求值。沿各文件中导入的书写顺序深度优先访问，先初始化依赖，最后执行入口。循环导入报错。同一模块在单次编译中只初始化一次，多条路径导入同一模块的绑定共享值。不同编译之间不共享模块状态。

库顶层只接受导入及 `const`、函数、元素和宏声明。库的初始化器及其调用的函数不能执行 `println(value)`、`seed!`、`Math.random()`、`getCTM()`、`getLocalMatrix()` 或 `d3.project(view,p)`。将这类计算放在入口执行期间调用的函数或宏中。初始化器可以调用 [`std:audio`](std-audio_CN.md) 中的 `noise` 和 `mdct`。

函数与宏捕获声明处的词法环境。例中 `lamp` 可以访问 `glow` 和 `radius`，即使入口没有导入它们。需要相互遮挡的几何记录应传入同一个场景。宏只在调用时产生节点或声音事件，每次调用独立展开。重复调用时，可分别放入不同的命名组来复用局部 ID，见第 3.2 节。

#### 宿主函数

用 `extern function add(a,b);` 或 `export extern function add(a,b);` 声明，以分号结束，无函数体。参数规则与普通函数相同。例如 `add(b:22,a:20)` 向宿主依次传入 20 和 22。宿主通过 SDK 显式注册函数。即使导入时取了别名，绑定仍按声明模块和原名查找。短名只对应入口模块。包保存声明和源码位置，加载执行时由宿主重新提供绑定。

初始化前检查所有已链接声明，包括未使用的声明。缺失绑定报 `E_BINDING`。参数数量不符或授权了未知参数名报 `E_SIGNATURE`。解构按绑定名逐项计数，剩余参数占一个位置。

宿主收到的对象默认只读，可按形参名显式授权写入。可写与只读实参共享对象或字节区间交叠时，在进入宿主前报 `E_READONLY`。不可变值保持不可变。抛错前已完成的写入保留。回调 VELA 共享调用方的预算。重置或关闭实例后原句柄失效。

在动态场景中可先绑定固定结果，例如先写 `const speed=add(1,2);`，再写 `circle! $(speed*time) 5 2;`。重放时可复用匹配的记录。若观察属性直接调用 `add(time,2)`，输入随时间变化，报 `E_STAGE_EFFECT`。

### 11.3 图片字节

[`std:image`](std-image_CN.md) 只导出 `read(path)`，以不可变的 `Bytes` 返回 PNG、JPEG 或 WebP 文件的原始字节。路径以 `./` 或 `../` 开头，相对于写下调用表达式的源文件解析，须在项目根目录内。读取需要文件访问权限。编译器检查格式和基本结构，不解码像素。

`data.byteLength` 表示字节数。`Bytes` 按引用比较，不支持索引、迭代、文本或数值转换，也不能直接序列化为 JSON。作为字段值时，只能用于 SVG `image` 和 `feImage` 的 `href` 或 `xlink:href`，且仅接受上述三种图片格式。

### 11.4 类型化数组

在 VELA 中，类型化数组不可变，按引用比较。可读取 `a.length`、`a.byteLength` 和 `a[i]`，下标从 0 开始，越界返回 `undefined`。可用 `for...of` 迭代。类型化数组不能直接转换为文本、数值或 JSON，也不能作为图片 `Bytes` 使用。要序列化元素，先转为普通数组，如 `JSON.stringify(Array.from(a))`。

## 12 编译期验证

入口文件可以在导入之后、第一条创作语句之前声明一组不可变数值参数。编译器先验证默认值组合，再验证合并覆盖值后的组合。两者都必须满足定义域和全部 `where` 条件。

```vela
vela! 0.9;
params! (N: ℕ[3,100]=12, R: ℝ[2,10]=5)
const r: ℝ(0,2] = R/(2*N);
svg! { circle! 0 0 $r; }
verify! { 0 < r < R; }
verify! ideal { N ≥ 10 → r ≤ R/20; }
```

普通代码在绑定、写入、传参和返回时检查标注。`where` 和文件级 `verify!` 块内的分号分隔独立的只读命题，`=` 表示相等，`^` 表示乘方。块外表达式规则保持不变。`verify!` 检查当前实例，`verify! ideal` 检查允许的参数族，`verify! artifact` 检查指定产物。每条命题单独报告已证明、反例或未知。定义域、量词、可证明的子集和产物语义见[编译期验证规范](verification_CN.md)。

库文件可在自身作用域内声明 `verify! ideal`。含理想验证块的文件还会自动验证形参均为有界标量且返回值有标注的函数。

## 附录 文法摘要

方括号表示可选项，花括号表示重复，双引号表示终结符。`expr` 的运算符和优先级见第 4 节。`computationBlock` 只包含计算语句，内部的分支和循环继承这一限制。下列模式用于声明和参数，解构赋值还允许将绑定目标替换为可写的属性或下标。形参、解构模式和跳转还须满足第 5、6 节的上下文规则。`space`、`setting` 和空间图元遵守第 9 节的位置限制。`rawText` 两端的 `=` 数量相同，`rawCharacters` 截止到第一个匹配的结束分隔符之前（见第 2.3 节）。

```ebnf
file       = "vela!" version ";"
             ( { import } [ params ] { visual | export | verify | duration } | "raw-svg!" string ";" ) ;
params     = "params!" "(" input { "," input } [ "," ] ")" [ "where" claims ] [ ";" ] ;
input      = identifier [ ":" domain ] "=" signedLiteral ;
domain     = ( "ℕ" | "ℤ" | "ℝ" | "ℝ²" | "ℝ³" | "ℝ⁴" ) [ interval ] ;
interval   = ( "[" | "(" ) signedLiteral "," signedLiteral ( "]" | ")" ) ;
verify     = "verify!" [ "ideal" | "artifact" ] claims ;
claims     = "{" proposition ";" { proposition ";" } "}" ;
version    = digit { digit } "." digit { digit } ;
digit      = "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" ;
import     = "import" "{" ( names "}" "from" ( identifier | modulePath )
                          | [ names ] "}" "from" stdModule ) ";"
           | "import" "*" "as" identifier "from" ( identifier | velaPath | stdModule ) ";" ;
velaPath   = modulePath (* .vela *) ;
names      = named { "," named } [ "," ] ;
named      = identifier [ "as" identifier ] ;
export     = "export" ( "const" initialized { "," initialized } ";" | function | external | macro ) ;
visual     = statement | element | emit | special | macro | sound ;
fragment   = "fragment" block ;
emit       = "emit!" value ";" ;
sound      = "sound!" value { ("begin" | "track") "=" value } ";" ;
duration   = "duration!" value ";" ;
element    = name "!" { value } { attribute | spread } ( ";" | block | rawText ) ;
rawText    = "{" { "=" } "|" rawCharacters "|" { "=" } "}" ;
attribute  = name "=" value ;
spread     = "..." insertion ;
value      = atom | string | "$" insertion ;
insertion  = identifier { "." identifierName | "[" expr "]" } | "(" expr ")" ;
name       = QName | quotedQName ;
special    = ( "text!" | "cdata!" | "comment!" ) value ";"
           | "pi!" target value ";" ;
block      = "{" { visual } "}" ;
macro      = "macro" identifier parameters block [ ";" ] ;
parameters = "(" [ parameter { "," parameter } [ "," ] ] ")" ;
parameter  = pattern [ "=" expr ] | "..." pattern | "**" identifier ;
pattern    = identifier | arrayPattern | objectPattern ;
arrayPattern  = "[" { [ parameter ] "," } [ parameter ] "]" ;
objectPattern = "{" [ member { "," member } [ "," ] ] "}" ;
member     = identifier [ "=" expr ] | fieldName ":" pattern [ "=" expr ] | "..." identifier ;
fieldName  = identifierName | jsString | number | "[" expr "]" ;
object     = "{" [ field { "," field } [ "," ] ] "}" ;
field      = identifier | fieldName ":" expr | "..." expr ;
array      = "[" [ argument { "," argument } [ "," ] ] "]" ;
arguments  = "(" [ argument { "," argument } [ "," ] ] ")" ;
argument   = [ "..." ] expr | identifier ":" expr ;
statement  = binding ";" | expr ";" | seed | function | external | block | condition | loop | selection
           | "return" [ expr ] ";" | "break" ";" | "continue" ";" ;
seed       = "seed!" [ number | "$" insertion ] ";" ;
binding    = "const" initialized { "," initialized } | "let" mutable { "," mutable } ;
initialized = pattern "=" expr ;
mutable    = initialized | identifier ;
computationBlock = "{" { statement } [ expr ] "}" ;
external   = "extern" "function" identifier parameters ";" ;
function   = "function" identifier parameters computationBlock [ ";" ] ;
body       = block | expr ";" | seed | condition | loop | selection
           | "return" [ expr ] ";" | "break" ";" | "continue" ";"
           | element | emit | special | sound ;
condition  = "if" "(" expr ")" body [ "else" body ] ;
loop       = "while" "(" expr ")" body
           | "do" body "while" "(" expr ")" ";"
           | "for" "(" [ binding | expr ] ";" [ expr ] ";" [ expr { "," expr } ] ")" body
           | "for" "(" ( "let" | "const" ) pattern "of" expr ")" body ;
selection  = "switch" "(" expr ")" "{" { label { visual } } "}" ;
label      = "case" expr ":" | "default" ":" ;
```
