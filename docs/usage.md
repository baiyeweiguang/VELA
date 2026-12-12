# VELA 0.1 编译器使用与测试

## 编译 SVG

在项目根目录用 Python 3.10 或更高版本运行以下命令。编译器只依赖标准库。

```bash
python3 -m vela examples/07-ball.vela -o ball.svg
```

用浏览器打开 `ball.svg` 查看动画。编译器不加载外部资源，也不执行脚本。浏览器可能执行 SVG 中的脚本和事件处理代码，请在隔离环境中打开来源不明的文件。

| 使用方式 | 调用命令 |
| --- | --- |
| 在项目根目录直接运行 | `python3 -m vela input.vela -o output.svg` |
| 在项目根目录执行 `python3 -m pip install .` 后使用 | `vela input.vela -o output.svg` |
| 使用单文件发行包 | `python3 vela.pyz input.vela -o output.svg` |

省略输入路径或传入 `-` 时，编译器从标准输入读取 UTF-8。省略 `-o` 时，SVG 写入标准输出。诊断信息写入标准错误。退出码 `0` 表示成功，`1` 表示编译或检查失败，`2` 表示命令行用法或文件读写错误。

## 检查文档

```bash
python3 -m vela --check examples/07-ball.vela
python3 -m vela --check --strict-refs examples/05-filter.vela
python3 -m vela --steps examples/05-filter.vela
```

- `--check` 检查完整文档并尝试序列化，不写出 SVG。检查范围包括语法、命名空间、位置参数和重复属性。路径几何、CSS 和脚本语义交由运行环境处理。
- `--strict-refs` 将文档结束时仍未解析的本地引用及重复 ID 视为错误。默认模式下，两者只产生警告。
- `--steps` 在完整节点头、叶节点、文本、特殊节点、闭合块和文档末尾分别输出一行 JSON。出错时可读取之前已经通过检查的步骤。

例如，[滤镜样例](../examples/05-filter.vela)先使用 `filter="url(#shadow)"`，再定义 `filter id=shadow`。前者会使 `shadow` 出现在 `pending` 列表中，后者会将它移除。最终所有本地引用都能解析，因此严格检查通过。

引用检查识别 `href`、XLink `href`、常用绘制属性和样式中的简单 `url(#id)`，以及 SMIL `begin`、`end` 中常见的同步与事件引用。`dependencies` 仅反映这些静态引用的状态。外部资源、动态脚本、复杂 CSS 转义和基准 URI 需要在宿主环境中检查。`runtime_checked` 为 `false`。

### 定位错误

```bash
printf '!vela 0.1;\nsvg { circle 10 30 4 r=10; }\n' | python3 -m vela --check
```

```text
<stdin>:2:22: error: 属性 r 重复或与位置参数冲突
  svg { circle 10 30 4 r=10; }
                       ^
```

行、列从 1 开始，列按 Unicode 码点计数。这里第三个位置参数 `4` 已经指定半径。要将半径设为 10，可改写为 `circle 10 30 10;`。

### 导出前缀快照

```bash
printf '!vela 0.1; svg { g { circle r=4;' | python3 -m vela --snapshot
```

`--snapshot` 在完整节点边界临时闭合尚未结束的块。未写完的字符串、参数不足的节点头、缺少分号的叶节点仍然会报错。快照允许前向引用，不能与 `--strict-refs` 同用。

## Python 接口

```python
from vela import Parser, compile_svg, parse, serialize

source = "!vela 0.1; svg { use #dot; circle r=3 id=dot; }"
assert compile_svg(source) == serialize(parse(source))

parser = Parser(source)
for step in parser.steps():
    print(step.kind, step.name, sorted(parser.references.pending))
    preview = serialize(parser.document)
```

每份输入创建一个 `Parser` 实例。`step.offset` 是从 0 开始的源字符串字符位置。`parse` 返回文档树，`serialize` 和 `compile_svg` 返回字节串。

结构化文档输出 UTF-8。序列化时保留属性是否存在、属性的字符串值、命名空间和子节点顺序。只写出显式文本，不额外插入缩进或末尾换行。XML 的引号、实体拼写、空元素写法和属性排列可以不同。

`!raw-svg` 用于传递整份 XML 源文。编译器检查外层语法和输出编码，按 XML 声明编码，未声明时使用 UTF-8。内部 XML 不参与结构或引用检查，对应的 `structure_valid` 和 `dependencies` 为 `null`。

## 统计样例字符数

从项目根目录运行以下代码可复现 [README 中的对比](../README.md#样例字符数对比)。按 UTF-8 解码后计算 Unicode 码点数，保留原有空白、换行和注释。

```python
from pathlib import Path
from vela import compile_svg

for path in sorted(Path("examples").glob("*.vela")):
    source = path.read_bytes().decode("utf-8")
    reference = path.with_suffix(".svg").read_bytes().decode("utf-8")
    compiled = compile_svg(source).decode("utf-8")
    print(path.stem, len(source), len(reference), len(compiled))
```

每行依次列出样例名、VELA 源文件字符数、配对 SVG 文件字符数、重新编译的 SVG 字符数。前七份配对 SVG 文件末尾都有一个换行符，字符数比编译输出多 1。鹈鹕样例的配对 SVG 与编译输出逐字节相同。

## 验证

运行结构与命令行测试。

```bash
python3 -m unittest discover -s tests -v
```

运行浏览器渲染测试需要 Playwright、Pillow 和 Chromium。已有系统 `chromium` 时可跳过浏览器安装。

```bash
python3 -m pip install playwright pillow
python3 -m playwright install chromium
python3 -m tests.render
```

结构测试使用独立的 XML DOM 解析器比较编译输出和配对 SVG，检查前缀、命名空间、属性存在性与值、有序文本、注释、CDATA 及处理指令，忽略属性排列。

渲染测试在 Chromium 中分别加载两份 SVG，拦截外部请求，按下表的时间和事件采样，逐像素比较 RGB 值。前七组视口为 420 × 240，第 08 组为 960 × 720，设备像素比均为 1。测试禁用 Chromium 的局部栅格化，以避免跳转动画时间后静态路径边缘出现抗锯齿差异。

| 样例 | 主要覆盖 | 采样时刻（秒）及事件 |
| --- | --- | --- |
| [01](../examples/01-basics.vela) | 线性渐变、裁剪、复用、混合文本 | 0 |
| [02](../examples/02-smil.vela) | 属性、变换、同步起点、mpath、set | 0、0.5、2.5、5.25，随后点击 trigger |
| [03](../examples/03-css.vela) | CSS 关键帧与运动路径 | 0、0.25、1.5、4 |
| [04](../examples/04-text-foreign.vela) | XHTML、自定义命名空间、空白和特殊节点 | 0 |
| [05](../examples/05-filter.vela) | 几何、径向渐变、滤镜链、XLink 前向引用 | 0 |
| [06](../examples/06-script.vela) | 内联路径动画、JavaScript 事件 | 0、1、2，随后点击 button |
| [07](../examples/07-ball.vela) | 循环移动的圆和文字 | 0、0.75、1.5、2.25 |
| [08 鹈鹕骑行](../examples/08-pelican.vela) · [SVG 动画](../examples/08-pelican.svg) | 脚蹼踩踏、车轮旋转、围巾路径变形、眨眼与首尾衔接 | 0、0.4、0.8、1.2、1.44、4.8 |

完整运行会比较 8 组文档结构和 26 对画面。第 08 组还检查脚蹼和车轮反光片的位置变化，并比较第 0 秒和第 4.8 秒的画面，验证循环首尾衔接。
