# VELA 0.2 与 JavaScript 的常见差异

VELA 在编译期执行 JavaScript 子集。写入 SVG 的字面量脚本由浏览器执行。下面的差异只适用于编译期。

## 绘图中可以直接使用的写法

| 任务 | 写法 |
| --- | --- |
| 生成 12 个等间距角度 | `Array.from({length:12},(_,i)=>30*i)` |
| 把数值转换成六位颜色 | `"#"+(0x0479ff).toString(16).padStart(6,"0")` |
| 从颜色提取红色通道 | `(parseInt(hex.slice(1),16)>>>16)&255` |
| 计算最远点到原点的距离 | `Math.max(...points.map(([x,y])=>Math.hypot(x,y)))` |
| 筛选并按深度排序 | `items.filter(p=>p.visible).sort((a,b)=>a.z-b.z)` |
| 从可选配置中取线宽，保留 0 | `theme?.stroke?.width??2` |
| 提取样式并给半径设默认值 | `const {r=4,...style}=options;` |
| 去重并保持顺序 | `[...new Set(colors)]` |
| 用名称索引调色板 | `const colors=new Map(Object.entries(palette));` |

## 语法边界

| JavaScript 中的写法 | VELA 编译期写法或限制 |
| --- | --- |
| `var x=1`、`let a=1,b=2`、自动插入分号 | 用 `let` 或 `const`，每条声明一个标识符或一个解构模式，显式写分号 |
| 单行无花括号的分支和循环、`for...in` | 循环和条件体写花括号。遍历对象用 `for(const [k,v] of Object.entries(o)){...}` |
| `==`、`!=`、`typeof`、`instanceof` | 相等比较用 `===` 或 `!==`。可用 `?.`、`??` 和 `Number.isFinite` 处理可选值 |
| BigInt | 数值为 binary64，支持十、十六、二、八进制字面量和数字分隔符。位运算采用 32 位整数 |
| 数组空位、跳跃写入、修改 `length`、`delete` 运算符 | 使用密集数组。可覆盖已有项、写入下一个下标，或用 `push`、`pop`。`Map`、`Set` 支持 `.delete(key)` |
| 对象计算键、存取器、类、`this`、原型操作 | 用普通数据对象、函数和闭包。动态键可在创建后用 `obj[key]=value;` 写入 |
| 任意构造函数 | `new` 只允许直接构造内置 `Map` 和 `Set`。创建数组用 `[]` 或 `Array.from` |
| `try/catch`、`throw`、模块、生成器、`async/await`、正则字面量 | 编译期没有这些语法。编译错误由命令行或调用方处理 |

## 回调与运行环境

- `map`、`filter`、`reduce`、`sort`、`forEach` 等接受计算函数。要生成图形，请在视觉块里用 `for...of` 调用宏。宏不能传给数组或集合方法。
- `split`、`replace` 使用字面字符串匹配。`replace` 处理第一个匹配，可接受替换函数。
- 内置方法按[编译期基础 API](api.md)提供。`JSON`、`Date`、`Math.random`、`eval`、DOM、文件和网络接口均不在其中。
- SVG 属性插值只接收字符串或有限数。用 `points.map(p=>p.join(",")).join(" ")` 将坐标数组转换成 `points` 属性。

详见[语法规范](spec.md)和[执行预算](usage.md#执行步骤与来源)。
