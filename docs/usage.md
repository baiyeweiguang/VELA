# 使用 VELA 0.2

## 编译与诊断

从项目根目录运行。编译、检查、导入和格式化只需要 Python 3.10 或更高版本。运行 `python -m pip install .` 后也可使用 `vela` 命令。

```bash
python -m vela compile examples/08-pelican.vela -o pelican.svg --manifest pelican.json
python -m vela check examples/05-filter.vela --strict-refs
python -m vela steps examples/05-filter.vela --snapshot-dir snapshots
python -m vela import-svg examples/02-smil.svg --fidelity exact -o smil.vela
python -m vela fmt smil.vela --compact -o compact.vela
```

省略输入时从标准输入读取。`compile`、`import-svg`、`fmt`、`optimize` 省略 `-o` 时写标准输出。文件输出在完整处理成功后原子替换。`check` 成功时不输出图形。默认报告重复 ID 和未解析的本地引用，`--strict-refs` 在文档结束时把它们视为错误。引用检查覆盖常见 `href`、`url(#id)` 和 SMIL 时间引用。不会读取外部资源或推断脚本构造的引用。

诊断含错误码、文件、行列、片段和可用的调用链及输出节点。`--json-errors` 以 JSON Lines 写入标准错误。位置按 Unicode 码点计算，行列从 1 开始，源码偏移从 0 开始。

| 错误码 | 检查项 |
| --- | --- |
| `E_VERSION`、`E_PARSE`、`E_UNSUPPORTED` | 版本头、文法、未支持的构造 |
| `E_NAME`、`E_UNINITIALIZED`、`E_TYPE` | 绑定、初始化、数据类型 |
| `E_CONTROL_FLOW`、`E_MACRO_CONTEXT` | 跳转范围、宏的调用位置和返回值 |
| `E_SVG_VALUE`、`E_DUP_ATTR` | 插入值和重复属性 |
| `E_NAMESPACE`、`E_XML`、`E_REFERENCE` | 前缀、XML 合法性、静态引用 |
| `E_BUDGET` | 预算耗尽或取消 |

## 执行、步骤与来源

解析器先解析所有分支和声明，构造计算与视觉语法树。解释器在词法作用域中运行程序，生成具体 XML 节点。属性在节点头求值时固定。命名空间解析完成后再展开 SVG 位置参数。序列化器按原顺序输出节点，不添加缩进文本。

`steps` 按行输出事件。`syntax` 表示语法检查完成，`computed` 表示一条计算语句完成，`node` 表示节点或批次提交，`reference_pending` 表示出现待解析引用，`document` 表示文档完成。每次事件附当前 `pending` 列表。已开始的父元素在调试快照中临时闭合。每次宏调用和直接视觉循环的一次迭代分别作为整体提交。快照不包含失败批次的一部分。

`--manifest` 记录源码和输出 SHA-256、解释器版本、平台、限制、执行步数、输出大小、前序节点来源和宏调用偏移。编译器不会执行输出中的 CSS、JavaScript 或 SMIL，`runtime_checked` 保持 `false`。打开来源不明的 SVG 前应检查脚本及外部引用。

| 参数 | 默认上限 |
| --- | ---: |
| `--max-steps` | 5,000,000 |
| `--max-depth` | 256 次调用 |
| `--max-array` | 单个数组、对象、Map、Set 或展开后的调用实参列表 1,000,000 项 |
| `--max-string` | 单个字符串 8,000,000 个 UTF-16 码元 |
| `--max-nodes` | 100,000 个节点 |
| `--max-output` | 33,554,432 字节 |
| `--max-allocation` | 268,435,456 字节的累计分配估算 |

清单中的 `step_version` 为 2。语句、表达式、调用、参数绑定、循环、解构、集合遍历、排序和批量处理都计入预算。迭代器、回调和宏与主程序共用预算。分配预算采用解释器内部估算，实际进程内存还包括解析树、Python 运行时和输出缓存。极深嵌套还受 Python 栈限制。超越函数结果可能随平台数学库略有变化。命令行可用 Ctrl+C 中断。

## XML 导入与格式化

`import-svg` 保留元素及属性 QName、命名空间声明、属性字符串、所有子节点顺序、混合文本、显式空白、注释、CDATA 和 PI。导入器实际编译并重新解析输出，核对结构。比较忽略属性排列、引号选择、实体写法和空元素写法。XML 声明不作为 PI，XML 换行按解析规则标准化。读取源字节或属性顺序的脚本可能观察到序列化差异。

结构化导入拒绝 DTD。需要保留这类整文时，在版本头后单独写 `!raw-svg` 字符串。此模式标记为 `opaque`，跳过结构和引用检查。格式化器按解析器记录的词法单元排版，移除 VELA 源码注释，保留字符串与显式 XML 注释。

## 精确优化

```bash
python -m pip install '.[bench]'
python -m vela bench prepare
python -m vela optimize examples/02-smil.vela --encoding o200k_base -o small.vela
python -m vela compile small.vela -o small.svg
```

`bench prepare` 下载并校验分词数据，默认放在当前目录 `.cache/vela-tokenizers`。可设置 `VELA_TOKENIZERS` 指向其他目录。之后离线计数。静态输入的优化器尝试复用分号序列、字符串、相同子树和属性集合。每次比较完整源码的 Token 数并重新编译，只采用结构相同且成本降低的候选。算法按顺序搜索，不能保证全局最短。含计算语句的程序只比较原文和紧凑排版，避免重排副作用。

## Python 接口

```python
from pathlib import Path
from vela import Compiler, Limits, VelaError, compile_svg, format_source, import_svg, optimize

source = import_svg(Path("examples/07-ball.svg").read_bytes())
compact = format_source(source, compact=True)
svg_bytes = compile_svg(compact, strict_refs=True)
short = optimize(compact, encoding="o200k_base")

vm = Compiler(short, limits=Limits(steps=100_000), cancel=lambda: False)
try:
    output = vm.compile()
    manifest = vm.manifest(output)
except VelaError as error:
    print(error.diagnostic(short, "short.vela"))
```

每次构造一个 `Compiler` 实例。`on_step(event, document)` 在步骤处同步调用，传入当前文档。需要历史快照时请在回调内调用 `serialize(document)` 保存字节。`cancel` 返回真时终止。`Parser(source).parse()` 返回源语法树，`parse(source)` 返回执行后的 XML 树。

## 测试与复现

```bash
python -m pip install '.[bench,render]'
python -m vela bench prepare
python -m unittest discover -v
VELA_RENDER_EVIDENCE=benchmarks/results/render.json python -m tests.render
python -m vela bench repr --manifest benchmarks/pairs.jsonl --render-evidence benchmarks/results/render.json --out benchmarks/results/repr.jsonl
python -m vela bench repr --manifest benchmarks/programs.jsonl --render-evidence benchmarks/results/render.json --out benchmarks/results/programs.jsonl
python -m vela bench generate --config benchmarks/api.json --tasks benchmarks/tasks.jsonl --out benchmarks/results/dry-run.jsonl
python benchmarks/export_csv.py
```

Node.js 用于计算结果对照。浏览器测试优先使用系统 Chromium，也可预先运行 `python -m playwright install chromium`。缺少 Node.js 或词表时，相关单元测试标为跳过。渲染测试仅加载已审查的项目样例并拦截外部请求。详见[基准报告](benchmarks.md)。
