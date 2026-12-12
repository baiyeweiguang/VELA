# VELA 0.2 语法

## 文档

文件使用 UTF-8 和 `.vela` 扩展名。开头可有一个 BOM。第一个语句为 `!vela 0.2;`。标识符和 XML 名称区分大小写。

```vela
!vela 0.2;
const r=8;
svg "0 0 100 40" {
  circle 20 20 $r fill=#197b92;
  text 40 24 { !text "VELA"; }
}
```

结构化文档展开后恰有一个 SVG 命名空间的 `svg` 根元素。根外可放处理指令、XML 注释和仅含空格、制表符、回车或换行的文本。

另一种文档形式是版本头后仅有 `!raw-svg "整份文档";`。它要求一个双引号或三双引号字符串，不解析内部结构。

## 语句与块

以下文法用方括号表示可选项，花括号表示重复，双引号表示终结符。`expr` 表示计算表达式。

```ebnf
file       = "!vela" "0.2" ";" ( { visual } | "!raw-svg" string ";" ) ;
visual     = statement | element | special | macro ;
element    = name { value } { attribute | spread } ( ";" | block ) ;
attribute  = name "=" value ;
spread     = "..." ( identifier | "(" expr ")" ) ;
value      = atom | string | "$" identifier | "$(" expr ")" ;
name       = QName | quotedQName ;
special    = ( "!text" | "!cdata" | "!comment" ) value ";"
           | "!pi" target value ";" ;
block      = "{" { visual } "}" ;
macro      = "macro" identifier parameters block ;
parameters = "(" [ parameter { "," parameter } [ "," ] ] ")" ;
parameter  = pattern [ "=" expr ] | "..." pattern ;
pattern    = identifier | arrayPattern | objectPattern ;
arguments  = "(" [ argument { "," argument } [ "," ] ] ")" ;
argument   = [ "..." ] expr ;
statement  = binding ";" | expr ";" | function | block | condition | loop | selection
           | "return" [ expr ] ";" | "break" ";" | "continue" ";" ;
binding    = ( "let" | "const" ) pattern "=" expr | "let" identifier ;
function   = "function" identifier parameters computationBlock ;
condition  = "if" "(" expr ")" block [ "else" ( block | condition ) ] ;
loop       = "while" "(" expr ")" block
           | "do" block "while" "(" expr ")" ";"
           | "for" "(" [ binding | expr ] ";" [ expr ] ";" [ expr ] ")" block
           | "for" "(" ( "let" | "const" ) pattern "of" expr ")" block ;
selection  = "switch" "(" expr ")" "{" { label { visual } } "}" ;
label      = "case" expr ":" | "default" ":" ;
```

视觉块包括文件顶层、元素内容和宏体。函数体是计算块 `computationBlock`，其中的块和分支也只包含计算语句。函数和宏声明的结束花括号后可附分号。没有自动分号插入。

在视觉块的语句起点，声明和控制关键字进入计算语法。名称后紧随调用括号、赋值目标后跟赋值符号或自增自减符号时，按计算语句解析。其他元素头按 XML 名称读取。可用括号标记独立的计算表达式。与关键字冲突或有歧义的 XML 名称用双引号包围，例如 `"function" "class"=item;`。

词法边界可放空白、`//` 行注释或 `/* … */` 块注释。裸值内部的 `http://` 和颜色前的 `#` 都是内容。

## SVG 头与特殊节点

元素名之后依次写完整的一组位置参数、任意数量的具名属性和属性展开。位置组可整体省略。名称和各字段之间以空白分隔。叶节点以 `;` 结束，有子节点的元素使用花括号。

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

- 裸值由 ASCII 字母、数字或 `-+_./:#%@` 组成。以注释起始符或展开标记开头的值加引号。
- 双引号字符串按 JSON 解码。三双引号字符串保留内部文字，遇到下一组三双引号结束。两者内部的 `$` 都是文本。
- `r=1+2` 的属性值是字符串 `1+2`。`r=$(1+2)` 的值为 `3`。`$name` 与 `$(expr)` 各占据一个完整值，结果只能是字符串或有限数。数值按 JavaScript 十进制规则转换。
- `...name` 或 `...(expr)` 展开普通对象的自有数据字段。按从左到右的顺序求值，在当前位置固定属性字符串。位置字段、显式属性和展开字段的扩展名不能重复。需要覆盖时先构造 `{...pen,stroke:"blue"}`。
- `!text` 表示文本，包含前后空白。`!cdata`、`!comment`、`!pi` 分别表示 CDATA、注释和处理指令。PI 目标是静态 XML 名称且不能为任意大小写的 `xml`。CDATA 不能含 `]]>`，注释不能含 `--` 或以 `-` 结尾，PI 数据不能含 `?>`。这三种节点不接受 CR。所有结构化内容遵循 XML 1.0 字符范围。
- 文本和属性值按实际字符书写，编译器在序列化时进行 XML 转义。源码缩进不产生文本节点。用 `!text " ";` 显式输出一个空格。

```vela
!vela 0.2;
svg {
  style { !text """.label { fill: navy; }"""; }
  text 5 20 "class"=label {
    !text "Hello ";
    tspan font-weight=bold { !text VELA; }
    !text "!";
  }
}
```

## 名称与命名空间

元素及属性名采用 XML QName。头中的命名空间声明作用于本元素及其后代。先计算所有属性和展开字段，再绑定 `xmlns` 声明，最后解析元素名、属性名与位置组。无前缀普通属性的命名空间为空。只有 SVG 命名空间的对应元素使用位置组。

直接输出根元素前只有预定义 `xml` 绑定。仅对无前缀、未显式声明默认命名空间的 `svg` 根补 `xmlns="http://www.w3.org/2000/svg"`。带前缀的根不设置子元素的默认命名空间。

宏在声明处捕获 XML 作用域，顶层宏的默认命名空间是 SVG。调用位置具有不同绑定时，展开节点按需补局部声明，保留原前缀。属性对象的键在使用它的元素头中解析。一个前缀在同一元素头中不能绑定多个 URI。

## 计算表达式

标识符可用字母、下划线或 `$` 开头，后续可有数字。声明、控制和字面量关键字不能作绑定名。每条声明写一个标识符或一个解构模式。

原子包括数值、单引号或双引号字符串、布尔值、`null`、`undefined`、标识符和括号表达式。数值可用十进制、科学计数法或 `0x`、`0b`、`0o` 前缀，数字之间可用单个下划线分隔，如 `0xff_80_00`。反引号模板字符串用 `${expr}` 插值。

数组写作 `[a,b]`，普通对象写作 `{x:1,"stroke-width":2}`。对象字段名可以是标识符、字符串或数值，支持同名字段简写 `{x}`。数组和对象内的 `...expr` 作浅展开。对象内后写的字段覆盖先写的同名字段。`new` 只允许直接构造内置的 `Map` 和 `Set`，如 `new Map([["ink","#145764"]])`、`new Set(xs)`。

| 从高到低 | 运算 |
| --- | --- |
| 访问、调用、后缀更新 | `.key`、`[expr]`、`(args)`、`?.key`、`?.[expr]`、`?.(args)`、`++`、`--` |
| 前缀 | `!`、`~`、`+`、`-`、`++`、`--` |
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

赋值和更新的目标是绑定、普通对象字段或数组下标。数组从零开始，支持覆盖已有项和写入恰好等于长度的下标。越界读取返回 `undefined`。空位、跳跃追加、负下标写入、写入 `length`、删除与原型操作均非法。

## 解构与控制流

- 数组模式按迭代顺序读取。`const [x,,z=0,...tail]=p;` 跳过第二项，`tail` 收集剩余项。对象模式按字段名读取。`const {x,y:top=0,...style}=o;` 把 `y` 绑定为 `top`，其余自有字段复制到 `style`。
- 模式可嵌套，可用于声明、参数、`for...of` 和普通赋值。`[x,y]=[y,x];` 交换已有变量。以对象模式开始的赋值语句须用括号，如 `({x,y}=point);`。可选链不能作为赋值目标。
- `for...of`、数组解构、数组展开和实参展开可读取数组、字符串、`Map`、`Set` 及集合迭代器。字符串按 Unicode 码点遍历。`Map` 产生键值对，`Set` 产生值，均按插入顺序。
- `switch` 从上到下用严格相等比较，命中后从对应位置继续执行，直到跳转或块结束。未命中时从可选且唯一的 `default` 开始。所有分支共享一个块作用域。
- `do { ... } while (test);` 先执行循环体，再判断条件。`break` 退出最近的循环或 `switch`。`continue` 进入最近循环的更新或条件判断阶段。两者都不能跨函数或宏。

## 函数、闭包与宏

```vela
!vela 0.2;
const ink={stroke:"#145764","stroke-width":2};
function angle(i,n) { return i*360/n; }
macro ticks(n) {
  for (let i=0;i<n;i++) {
    line 0 90 0 $(i%5===0?78:85) ...ink transform=$(`rotate(${angle(i,n)})`);
  }
}
svg "-100 -100 200 200" { ticks(60); }
```

每个块建立词法作用域。`const`、`let`、函数和宏共享名称空间，同一作用域不重复声明。内层可遮蔽外层。函数声明在进入块时可用，其他声明在执行到初始化之前不可读。`const` 固定绑定，所引用的数组和对象仍可修改。

函数表达式可写 `function(x){return x*x;}`、`x=>x*x` 或 `(x,i)=>{return x+i;}`。每次调用独立绑定参数。闭包访问定义环境中的当前值。`for` 的 `let` 循环变量及 `for/of` 绑定按迭代分离。`return` 的表达式须从同一行开始。无返回值的函数结果为 `undefined`。

函数、方法和宏调用的实参从左到右各求值一次。`...expr` 在当前位置依次展开可迭代值。可以混写普通实参和多个展开项，例如 `f(0,...xs,1,...ys)`。

函数、箭头函数和宏的形参从左到右初始化。缺少实参或值为 `undefined` 时才计算默认值，默认表达式可读取前面的参数。`...rest` 收集剩余实参为数组。形参和解构中的剩余项只能出现在末尾，不能带默认值或尾逗号。

```vela
!vela 0.2;
macro dot([x,y],{r=4,...style}={}) {
  circle $x $y $r ...style;
}
svg "0 0 100 40" {
  for (const [x,y] of [[20,20],[50,10],[80,20]]) {
    dot([x,y],{fill:"#197b92"});
  }
}
```

宏声明执行后可在视觉块中用 `name(args);` 调用。宏可接收计算函数、组合和递归，原位展开零个或多个节点。宏不能作为值传递，只能用 `return;` 提前结束。
