# VELA 0.1 通用模型转换指南

## 生成 VELA

以 `!vela 0.1;` 开头，接一个 `svg` 根元素。按绘制顺序写子节点。自定义前缀用 `xmlns:前缀="命名空间 URI"` 声明。

```vela
!vela 0.1;
svg "0 0 240 100" {
  circle 30 35 12 fill=#2563eb {
    animate cx values="30;210;30" dur=4s repeatCount=indefinite;
  }
  text 120 85 text-anchor=middle {
    "Hello ";
    tspan fill=#2563eb { "SVG"; }
    "!";
  }
}
```

- 叶元素以 `;` 结束。带子节点的元素用 `{ ... }` 包住内容，右花括号后不加分号。
- 沿用 SVG 的元素名和属性名，保留大小写、连字符和前缀。把所有属性写在 `{` 或 `;` 之前。
- 先写位置参数，再写 `属性名=值`。不确定参数顺序时，全部使用具名属性。
- 文本写成带引号的字符串，后接 `;`。需要的空格也写进字符串，例如上面的 `"Hello ";`。缩进和换行不会生成文本节点。

## 选择位置参数

只对 SVG 命名空间（`http://www.w3.org/2000/svg`）中的下列元素使用简写。使用简写时，按表中顺序给齐所有参数。原图只指定部分属性时，只写这些具名属性。同一属性只能写一次。

| 元素 | 位置参数顺序 |
| --- | --- |
| `svg` | `viewBox` |
| `rect`, `image`, `foreignObject` | `x`, `y`, `width`, `height` |
| `circle`, `radialGradient` | `cx`, `cy`, `r` |
| `ellipse` | `cx`, `cy`, `rx`, `ry` |
| `line`, `linearGradient` | `x1`, `y1`, `x2`, `y2` |
| `polygon`, `polyline` | `points` |
| `path` | `d` |
| `text`, `tspan` | `x`, `y` |
| `use`, `mpath`, `textPath` | `href` |
| `stop` | `offset`, `stop-color` |
| `animate`, `set` | `attributeName` |
| `animateTransform` | `attributeName`, `type` |
| `animateMotion` | `path` |

例如，`<circle r="12"/>` 写成 `circle r=12;`，不要补写 `cx`、`cy`。滤镜等表外元素直接写具名属性，例如 `feGaussianBlur in=SourceGraphic stdDeviation=3;`。

## 写值与字符串

- 值完整匹配 `[-+A-Za-z0-9_./:#%@]+` 时可以省略引号，例如 `-2.5`、`50%`、`#route`、`3s`。
- 其余值用双引号，按 JSON 规则转义。空字符串写成 `""`。将路径、坐标列表和关键帧列表各自作为一个值，例如 `path "M0 0L20 10";`、`values="0;1;0"`。
- 多行 CSS 或 JavaScript 可以用三引号原样写入，例如 `style { """.dot { fill: red; }"""; }`。保留全部空白和反斜杠。内容含 `"""` 时改用 JSON 字符串。
- `#` 和 `//` 都不能引入源码注释。XML 注释写成 `!comment "说明";`。

## SVG 转 VELA

1. 按 XML 解析后的顺序写出元素、文本、注释、CDATA 和处理指令。保留纯空白文本、混合文本中的空格和换行。
2. 在原元素上保留命名空间声明。按命名空间 URI 与局部名查表。对 `foreignObject` 内的 XHTML 元素使用具名属性。
3. 只有对应属性全部显式存在时才使用简写。保留数值写法、单位、路径、颜色、ID 和引用。只有 `xlink:href` 时写具名属性，不换成 `href`。
4. 保留分组、动画的父节点、时序和值。按原文写入 CSS 和 JavaScript。引用路径时写 `animateMotion dur=4s { mpath #route; }`。目标可以稍后定义。
5. 使用解析后的字符值。例如 SVG 的 `A &amp; B` 写成 `"A & B";`。CDATA 写成 `!cdata "内容";`，处理指令写成 `!pi target "数据";`。
6. 需要保留 DOCTYPE、自定义实体或整份 XML 源文时，在版本头后只写 `!raw-svg`、一个包含完整源文的字符串和分号。

## VELA 转 SVG

去掉版本头，展开位置参数，按原顺序输出节点。无前缀的 `svg` 根未声明默认命名空间时，添加 `xmlns="http://www.w3.org/2000/svg"`。保留显式声明，不添加其他缺省属性。

按 XML 上下文转义文本和属性。文本中的 `&`、`<` 分别写成 `&amp;`、`&lt;`，双引号属性值中的 `"` 写成 `&quot;`。属性中的制表符、换行、回车分别写成 `&#9;`、`&#10;`、`&#13;`，普通文本中的回车写成 `&#13;`。避免在普通文本中形成 `]]>`。不要在子节点之间插入额外空白。

遇到 `!raw-svg` 时直接输出字符串中的整份 XML 源文。遇到参数数量错误、重复属性或未声明的前缀，指出出错节点和原因，不自行猜测或补写。
