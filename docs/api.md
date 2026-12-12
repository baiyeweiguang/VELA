# 编译期基础 API

## 数值

数值为 binary64。`Math.PI`、`Math.E` 是常量。三角函数使用弧度。

| 调用 | 结果 |
| --- | --- |
| `Math.abs(x)` | 绝对值 |
| `Math.min(...xs)`、`Math.max(...xs)` | 返回全部实参的最小值或最大值。空数组展开后没有实参，分别返回正无穷或负无穷 |
| `Math.floor(x)`、`Math.ceil(x)`、`Math.trunc(x)` | 向下、向上或向零取整 |
| `Math.round(x)` | 最近整数，恰好居中时向正无穷取整，`Math.round(-1.5)` 得到 `-1` |
| `Math.sqrt(x)`、`Math.pow(x,y)` | 平方根、乘幂 |
| `Math.hypot(...xs)` | 各项平方和的平方根。`Math.hypot(x2-x1,y2-y1)` 计算两点距离 |
| `Math.log(x)`、`Math.exp(x)` | 自然对数、以 e 为底的指数。`Math.log(0)` 为 `-Infinity` |
| `Math.sin(x)`、`Math.cos(x)`、`Math.tan(x)` | 三角函数 |
| `Math.asin(x)`、`Math.acos(x)`、`Math.atan(x)`、`Math.atan2(y,x)` | 反三角函数和带象限的角度 |
| `Number(value)`、`String(value)` | 转成数值或字符串。无参数时分别得到 `0` 和 `""` |
| `Number.isFinite(value)` | 仅当参数本身是有限数时为真 |
| `parseInt(s,radix)`、`Number.parseInt(s,radix)` | 读取开头的整数。进制范围为 2 至 36，省略或为 0 时按十进制解析，`0x` 前缀选十六进制 |
| `parseFloat(s)`、`Number.parseFloat(s)` | 读取开头的十进制数，可含指数。`parseFloat("3.5px")` 得到 `3.5` |
| `x.toFixed(digits)` | 固定小数位的字符串。位数默认为 0，范围为 0 到 100 |
| `x.toString()`、`x.toString(radix)` | 转换为 2 至 36 进制字符串，默认十进制。10 至 35 用小写 `a` 至 `z` 表示 |

`(255).toString(16)` 得到 `"ff"`，`(-10.625).toString(2)` 得到 `"-1010.101"`。省略进制或传入 `undefined` 时使用十进制。其他进制参数先转为数值并向零截断，结果超出 2 至 36 或不是有限数时报告 `E_TYPE`。整数常量调用方法时可用括号分隔数字和属性访问符。

`NaN`、`Infinity`、`-Infinity` 可作为计算中间值。插入 SVG 之前可用 `Number.isFinite` 检查。`0.1+0.2` 转成字符串为 `"0.30000000000000004"`。要保留 `.10` 或 `-0.00` 的拼写，请直接写 SVG 字面量。

`parseInt` 和 `parseFloat` 忽略前导空白，读到无效后缀时停止，没有有效前缀则返回 `NaN`。`Number("3px")` 要求完整的数值字符串，结果为 `NaN`。

## 字符串

| 写法 | 行为 |
| --- | --- |
| `s.length`、`s[i]` | 按 UTF-16 码元计算长度和索引 |
| `s.slice(start,end)` | 左闭右开，负下标从末尾计算，省略末端时取到结尾 |
| `s.padStart(n,pad)` | 左侧重复填充至指定长度，默认填空格，不截短原串 |
| `s.split(sep,limit)` | 按字面字符串分隔，可限制结果项数。空分隔符按 UTF-16 码元拆分 |
| `s.replace(search,replacement)` | 仅替换第一个字面匹配。可传字符串或返回替换文本的回调 `(match,index,source)=>...` |
| `a+b`、模板字符串 | 连接字符串或组合带单位的属性值 |

替换串中的 `$$` 输出美元符，`$&` 插入匹配内容，<code>$&#96;</code> 和 `$'` 分别插入匹配前后的文本。回调的返回值直接作为替换文本。`split` 和 `replace` 使用字符串匹配，不接受正则表达式。

## 数组与对象

| 写法 | 行为 |
| --- | --- |
| `Array.from(source,fn)` | 从可迭代值或含 `length` 的类数组对象创建数组。可选回调接收值和索引。`Array.from("a😀")` 产生两个码点 |
| `xs.length`、`xs[i]` | 读取数组长度或元素 |
| `xs.push(a,b)` | 追加各项并返回新长度 |
| `xs.pop()` | 移除并返回尾项，空数组返回 `undefined` |
| `xs.slice(start,end)` | 浅复制左闭右开区间。负下标从末端计算，省略两端时复制整个数组 |
| `xs.map((v,i,a)=>expr)` | 按初始长度依次调用回调，参数为值、索引和原数组，结果组成新数组 |
| `xs.filter((v,i,a)=>test)` | 保留测试为真的原始项，返回新数组 |
| `xs.reduce((acc,v,i,a)=>expr,init)` | 从左到右累积。省略初值时取首项，空数组须提供初值 |
| `xs.forEach((v,i,a)=>{...})` | 依次执行计算回调，返回 `undefined` |
| `xs.sort(compare)` | 原地稳定排序并返回原数组。默认按字符串 UTF-16 顺序排列，`undefined` 排末尾。数值升序用 `(a,b)=>a-b` |
| `xs.join(separator)` | 拼接字符串，默认分隔符为逗号。`null` 与 `undefined` 作为空串 |
| `o.name`、`o["stroke-width"]` | 读写普通数据字段，缺失字段返回 `undefined` |
| `Object.keys(o)`、`Object.values(o)`、`Object.entries(o)` | 返回自有可枚举字段的键、值或 `[key,value]` 对。数组索引键按数值升序，其余字符串键按插入顺序 |
| `[...xs,x]`、`{...base,fill:"red"}` | 浅复制并追加或覆盖。嵌套对象仍共享引用 |
| `f(...xs)`、`xs.push(...ys)` | 将可迭代值的各项依次传入函数、方法或宏 |

计算函数可以接收和返回函数。函数体只处理数据。图形结构由视觉块和宏生成。

## Map 与 Set

`new Map(pairs)` 按键保存值，`new Set(values)` 按值去重。构造参数可以省略。键使用 SameValueZero 比较，两个 `NaN` 视为相同，`-0` 和 `0` 相同，两个对象仅在引用相同时相同。

| 写法 | 行为 |
| --- | --- |
| `m.get(k)`、`m.set(k,v)` | 读取或设置键值。缺失时返回 `undefined`，写入返回原 Map |
| `s.add(v)` | 添加一项，返回原 Set |
| `c.size`、`c.has(k)` | 读取项数、判断是否包含指定键或值 |
| `c.delete(k)`、`c.clear()` | 删除一项并返回是否成功，或清空全部项并返回 `undefined` |
| `c.keys()`、`c.values()`、`c.entries()` | 返回按插入顺序遍历的迭代器。可用于 `for...of`、`...` 和 `Array.from`，或调用 `next()` 获取 `{value,done}` |
| `c.forEach((v,k,c)=>{...})` | 按插入顺序调用计算回调，Set 的键和值相同 |

更新已有键保留顺序。删除后重新添加会排到末尾。遍历期间新插入的项也会被访问。直接遍历 Map 得到键值对，遍历 Set 得到值。

```vela
!vela 0.2;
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

## 用数组生成颜色

```vela
!vela 0.2;
const xs=[4,255,128];
const hex=x=>x.toString(16).padStart(2,"0");
const fill="#"+xs.map(hex).join("");
svg "0 0 100 100" {
  circle 50 50 $(Math.max(...xs)/6) fill=$fill;
}
```

圆的半径为 `42.5`，填充色为 `#04ff80`。`padStart` 为小于 16 的通道值补上前导零。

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
