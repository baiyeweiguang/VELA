# 编译期基础 API

## 数值

数值为 binary64。`Math.PI`、`Math.E` 是常量。三角函数使用弧度。

| 调用 | 结果 |
| --- | --- |
| `Math.abs(x)` | 绝对值 |
| `Math.min(a,b,…)`、`Math.max(a,b,…)` | 最小值或最大值，空参数分别返回正无穷或负无穷 |
| `Math.floor(x)`、`Math.ceil(x)`、`Math.trunc(x)` | 向下、向上或向零取整 |
| `Math.round(x)` | 最近整数，恰好居中时向正无穷取整，`Math.round(-1.5)` 得到 `-1` |
| `Math.sqrt(x)`、`Math.pow(x,y)` | 平方根、乘幂 |
| `Math.sin(x)`、`Math.cos(x)`、`Math.tan(x)` | 三角函数 |
| `Math.asin(x)`、`Math.acos(x)`、`Math.atan(x)`、`Math.atan2(y,x)` | 反三角函数和带象限的角度 |
| `Number(value)`、`String(value)` | 转成数值或字符串。无参数时分别得到 `0` 和 `""` |
| `Number.isFinite(value)` | 仅当参数本身是有限数时为真 |
| `x.toFixed(digits)` | 固定小数位的字符串。位数默认为 0，范围为 0 到 100 |
| `x.toString()` | 十进制字符串 |

`NaN`、`Infinity`、`-Infinity` 可作为计算中间值。插入 SVG 之前可用 `Number.isFinite` 检查。`0.1+0.2` 转成字符串为 `"0.30000000000000004"`。要保留 `.10` 或 `-0.00` 的拼写，请直接写 SVG 字面量。

## 容器

| 写法 | 行为 |
| --- | --- |
| `xs.length`、`xs[i]` | 读取数组长度或元素 |
| `xs.push(a,b)` | 追加各项并返回新长度 |
| `xs.pop()` | 移除并返回尾项，空数组返回 `undefined` |
| `xs.slice(start,end)` | 浅复制左闭右开区间。负下标从末端计算，省略两端时复制整个数组 |
| `xs.map((v,i,a)=>expr)` | 按初始长度依次调用回调，参数为值、索引和原数组，结果组成新数组 |
| `xs.join(separator)` | 拼接字符串，默认分隔符为逗号。`null` 与 `undefined` 作为空串 |
| `s.length`、`s[i]` | 按 UTF-16 码元计算字符串长度和索引 |
| `a+b`、模板字符串 | 连接字符串或组合带单位的属性值 |
| `o.name`、`o["stroke-width"]` | 读写普通数据字段，缺失字段返回 `undefined` |
| `[...xs,x]`、`{...base,fill:"red"}` | 浅复制并追加或覆盖。嵌套对象仍共享引用 |

计算函数可以接收和返回函数。函数体只处理数据。图形结构由视觉块和宏生成。

## 组合示例

```vela
!vela 0.2;
const center=[10,20];
const frames=[0,90,0].map(a=>[a,...center].join(" "));
svg {
  g {
    path "M10 20L10 2" stroke=black;
    animateTransform transform rotate values=$(frames.join(";"))
      dur=2s repeatCount=indefinite;
  }
}
```

`values` 展开为 `0 10 20;90 10 20;0 10 20`。路径、`keyTimes`、`dur` 与其他动画字段按普通 SVG 属性写入。
