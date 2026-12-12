# VELA 0.1 语法规范

## 1. 文档

VELA 源文件使用 UTF-8 编码，扩展名为 `.vela`。文件开头可有一个 UTF-8 BOM。版本头为 `!vela 0.1;`，必须出现在所有节点之前。

版本头之后的内容有两种互斥形式。

- **结构化文档**恰有一个 SVG 根元素。根元素前后可有任意数量的 XML 注释和处理指令。
- **整文形式**只包含一条 `!raw-svg` 指令。

```vela
!vela 0.1;
svg "0 0 120 80" {
  rect 10 10 100 60 rx=8 fill=#2563eb;
  text 60 45 text-anchor=middle fill=white { "VELA"; }
}
```

## 2. 文法

```ebnf
document    = header, (structured | rawDocument) ;
header      = "!vela", "0.1", ";" ;
structured  = { misc }, element, { misc } ;
misc        = comment | pi ;
rawDocument = "!raw-svg", string, ";" ;

element     = qname, { value }, { attribute }, (";" | block) ;
attribute   = qname, "=", value ;
block       = "{", { item }, "}" ;
item        = element | text | comment | cdata | pi ;
text        = string, ";" ;
comment     = "!comment", string, ";" ;
cdata       = "!cdata", string, ";" ;
pi          = "!pi", xmlName, string, ";" ;

qname       = ncName, [ ":", ncName ] ;
value       = atom | string ;
string      = jsonString | tripleString ;
```

## 3. 词法

### 3.1 空白与词界

字符串外的空格、制表符、回车和换行是排版空白。空白可以分隔词，不能结束节点或产生文本节点。`=` 两侧允许空白。

`{`、`}`、`;`、`=` 各自构成一个符号。双引号开始字符串。其余连续字符读到空白、上述符号、双引号或文件末尾为止。两个相邻的无引号词必须用空白分隔。

`#` 和 `//` 不引入注释。XML 注释使用 `!comment`。

### 3.2 名称

元素名和属性名使用 [XML QName](https://www.w3.org/TR/xml-names/#NT-QName)，区分大小写。前缀和局部名各为一个 `ncName`，即不含冒号的 XML 名称。处理指令的目标使用 [XML 1.0 Name](https://www.w3.org/TR/xml/#NT-Name)。

合法名称包括 `linearGradient`、`stroke-width`、`xml:space`、`xlink:href` 和 `ex:标注`。冒号两侧均须有名称，且 QName 至多包含一个冒号。

### 3.3 无引号值

`atom` 必须完整匹配正则表达式 `[-+A-Za-z0-9_./:#%@]+`，例如 `-2.5`、`1e-3`、`10px`、`50%`、`#f43f5e`、`#route` 和 `intro.end+0.2s`。

无引号值的内容是原始字符序列。空值和含空格、逗号、分号、括号或非 ASCII 字符的值必须写成字符串。

### 3.4 字符串

| 形式 | 定界与取值 |
| --- | --- |
| `jsonString` | 双引号定界，按 [JSON 字符串](https://www.rfc-editor.org/rfc/rfc8259#section-7)规则解码。空字符串写作 `""`。 |
| `tripleString` | 以 `"""` 开始，到下一组 `"""` 结束。定界符之间的字符逐字取值，包括反斜杠、缩进和首尾换行。 |

遇到连续三个双引号时优先识别三引号字符串。内容含连续三个双引号时，使用普通字符串和转义符。

`"a\nb"` 的值含一个换行符，`"""a\nb"""` 的值含反斜杠和字母 `n`。字符串中的 XML 实体拼写按字面取值，例如 `"&amp;"` 含五个字符。

结构化文档中，解码后的属性值、位置参数和各类文本必须满足 [XML 1.0 Char](https://www.w3.org/TR/xml/#NT-Char) 的字符范围。

## 4. 元素与属性

元素头依次包含元素名、位置参数和具名属性。元素头之后必须紧跟叶节点的 `;` 或子节点块的 `{`。块可以为空，以 `}` 结束，右花括号后不加分号。

在元素头中，若一个 QName 后的下一个非空白符号是 `=`，该 QName 为属性名。第一个具名属性之前的值都是位置参数。进入具名属性区后，不得再写位置参数。

```vela
!vela 0.1;
svg {
  circle 30 40 12 fill=red;
  circle cx=60 cy=40 r=12 fill=blue;
  circle r=5;
  filter id=blur {
    feGaussianBlur in=SourceGraphic stdDeviation=3;
  }
}
```

任意元素均可只写具名属性。省略的属性保持缺省。属性名按命名空间 URI 和局部名组成的展开名称判重，范围包括位置参数映射出的属性。

## 5. 命名空间

1. `xmlns` 声明默认命名空间，`xmlns:前缀` 绑定前缀。声明作用于当前元素及其子树，与声明在元素头中的位置无关。同一元素上不得重复声明同一前缀或默认命名空间。
2. 子元素继承父元素的绑定。局部声明可以覆盖继承的绑定，作用域在该元素结束时终止。`xmlns=""` 清除默认命名空间。带前缀的声明不能绑定空字符串。
3. 无前缀元素使用当前默认命名空间。无前缀普通属性不使用默认命名空间。使用前缀的名称必须能在当前作用域中解析。
4. `xml` 预绑定到 `http://www.w3.org/XML/1998/namespace`，该前缀与 URI 只能彼此绑定。`xmlns` 前缀仅用于命名空间声明。`http://www.w3.org/2000/xmlns/` 不能作为声明的目标 URI。
5. 根元素必须具有局部名 `svg` 和命名空间 URI `http://www.w3.org/2000/svg`。仅当根元素拼写为无前缀的 `svg` 且未显式声明 `xmlns` 时，隐式声明 `xmlns="http://www.w3.org/2000/svg"`。显式的 `xmlns=""` 不触发该规则。

```vela
!vela 0.1;
s:svg "0 0 200 80" xmlns:s="http://www.w3.org/2000/svg" {
  s:circle 20 40 12;
  s:foreignObject 40 0 160 80 {
    div xmlns="http://www.w3.org/1999/xhtml" {
      "Hello ";
      strong { "VELA"; }
    }
  }
}
```

## 6. 位置参数

先解析元素头中的命名空间声明，再按元素的展开名称匹配下表。表中元素的命名空间 URI 均为 `http://www.w3.org/2000/svg`，表内属性均无前缀。

表中元素可以省略整组位置参数，也可以严格按表中顺序给出全部位置参数。表外元素和其他命名空间的同名元素只能使用具名属性。

| 元素局部名 | 对应属性，按位置排列 |
| --- | --- |
| `svg` | `viewBox` |
| `rect` | `x`, `y`, `width`, `height` |
| `circle` | `cx`, `cy`, `r` |
| `ellipse` | `cx`, `cy`, `rx`, `ry` |
| `line` | `x1`, `y1`, `x2`, `y2` |
| `polygon` | `points` |
| `polyline` | `points` |
| `path` | `d` |
| `text` | `x`, `y` |
| `tspan` | `x`, `y` |
| `image` | `x`, `y`, `width`, `height` |
| `foreignObject` | `x`, `y`, `width`, `height` |
| `use` | `href` |
| `mpath` | `href` |
| `textPath` | `href` |
| `stop` | `offset`, `stop-color` |
| `linearGradient` | `x1`, `y1`, `x2`, `y2` |
| `radialGradient` | `cx`, `cy`, `r` |
| `animate` | `attributeName` |
| `set` | `attributeName` |
| `animateTransform` | `attributeName`, `type` |
| `animateMotion` | `path` |

每个位置只接收一个值。`svg "0 0 300 150"` 的四个数共同构成一个 `viewBox` 值。`use #dot;` 的参数映射到 `href`。带前缀的属性如 `xlink:href` 必须显式写出属性名。

| 非法元素头或节点 | 原因 |
| --- | --- |
| `circle 10 20;` | 位置参数不完整 |
| `circle 10 20 5 r=6;` | `r` 重复 |
| `circle cx=10 20 5;` | 具名属性之后出现位置参数 |
| `g 1;` | `g` 没有位置参数 |
| `g a:x=1 b:x=2 xmlns:a="urn:t" xmlns:b="urn:t";` | 两个属性的展开名称相同 |

## 7. 文本与特殊节点

子节点块中的字符串后接 `;` 构成一个普通文本节点。普通文本必须带引号。块中所有节点按出现顺序排列，包括只含空白的文本节点。

```vela
!vela 0.1;
svg {
  text 10 30 {
    "Hello ";
    tspan fill=red { "SVG"; }
    "!";
  }
}
```

| 节点 | 写法 | 约束 |
| --- | --- | --- |
| XML 注释 | `!comment "注释";` | 内容不得含 `--` 或以 `-` 结尾 |
| CDATA | `!cdata "a < b";` | 只能出现在子节点块中，内容不得含 `]]>` |
| 处理指令 | `!pi target "数据";` | 目标必须是 XML Name，不能为任意大小写组合的 `xml`。数据不得含 `?>` |

三种特殊节点的字符串内容均不得含回车符 U+000D。两种字符串定界方式均可用于普通文本和特殊节点。

## 8. 引用、动画与脚本

引用按属性值书写，允许引用后文定义的 ID。`#route` 可写成无引号值，`"url(#paint)"`、`"0;1;0"` 等含括号或分号的值必须使用字符串。

动画元素使用普通元素语法。`animateMotion` 可以使用一个路径参数，也可以省略位置参数并在块中写入 `mpath`。样式表和脚本内容使用普通文本或 CDATA。

```vela
!vela 0.1;
svg "0 0 200 80" {
  style { """.dot { fill: #2563eb; }"""; }
  circle r=6 class=dot {
    animateMotion dur=3s repeatCount=indefinite {
      mpath #route;
    }
  }
  defs { path "M10 40H190" id=route; }
  script { !cdata """if (1 < 2) { console.log("ok"); }"""; }
}
```

## 9. 整文形式

`!raw-svg` 后接一个字符串和分号。字符串的值是整份 SVG/XML 源文。该指令必须紧随版本头，不能置于元素内部，也不能与其他节点并列。

```vela
!vela 0.1;
!raw-svg """<?xml version="1.0"?>
<!DOCTYPE svg [<!ENTITY label "Hello">]>
<svg xmlns="http://www.w3.org/2000/svg"><text>&label;</text></svg>""";
```
