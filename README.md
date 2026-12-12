# VELA

**VELA 是一种面向通用大模型的紧凑视觉语言，既保留 SVG 的完整表达能力，又减少直接生成 SVG 时的语法冗余。**

## 鹈鹕的海岸骑行

<img src="examples/08-pelican.svg" alt="系着红围巾的白鹈鹕沿海岸骑自行车，远处有帆船和灯塔" width="560">

这段动画每 4.8 秒循环一次。鹈鹕踩踏 3 圈，车轮滚动 4 圈，围巾随风摆动。画面和动作全部写在一个 [VELA 文件](examples/08-pelican.vela)里，编译后可直接在浏览器中[播放 SVG 动画](examples/08-pelican.svg)。

同一段动画，**VELA 源文件有 23,470 个字符，编译后的 SVG 有 25,114 个字符**。用 VELA 少写了 1,644 个字符，约 6.5%。

## 为什么用 VELA

画一个圆，模型需要给出圆心和半径。画一排圆，坐标和半径可能各不相同，但 SVG 里每个圆都要重复写出 `cx`、`cy`、`r`。嵌套动画时，还要在结束标签里重复父元素名。

VELA 沿用 SVG 的元素名和文档树，用固定位置表示常用属性，用花括号表示嵌套。其他属性直接写成 `名称=值`。例如，[移动小球](examples/07-ball.vela)的完整源码如下。

```vela
!vela 0.1;
svg "0 0 300 150" {
  circle 30 60 20 fill=red {
    animate cx from=30 to=270 dur=3s repeatCount=indefinite;
  }
  text 150 130 text-anchor=middle {
    "Moving ball";
  }
}
```

编译器根据元素名展开位置参数。

| VELA 写法 | 对应的 SVG 属性 |
| --- | --- |
| `svg "0 0 300 150"` | `viewBox="0 0 300 150"` |
| `circle 30 60 20` | `cx="30" cy="60" r="20"` |
| `animate cx` | `attributeName="cx"` |
| `text 150 130` | `x="150" y="130"` |

22 种常用元素支持位置简写。任何元素都可以只写具名属性。例如，`circle r=12;` 只指定半径，`feGaussianBlur in=SourceAlpha stdDeviation=3;` 直接使用滤镜的原名和属性。命名空间、混合文本、CSS 和 JavaScript 都可以写进同一棵文档树。

## 样例字符数对比

| 样例 | .vela 文件 | .svg 文件 | 少写的字符数 |
| --- | ---: | ---: | ---: |
| 01 渐变与复用 | [531](examples/01-basics.vela) | [704](examples/01-basics.svg) | 173 |
| 02 SMIL 动画 | [1,033](examples/02-smil.vela) | [1,244](examples/02-smil.svg) | 211 |
| 03 CSS 动画 | [944](examples/03-css.vela) | [1,048](examples/03-css.svg) | 104 |
| 04 混合文本与命名空间 | [1,030](examples/04-text-foreign.vela) | [1,033](examples/04-text-foreign.svg) | 3 |
| 05 滤镜与前向引用 | [910](examples/05-filter.vela) | [1,098](examples/05-filter.svg) | 188 |
| 06 路径运动与脚本 | [436](examples/06-script.vela) | [527](examples/06-script.svg) | 91 |
| 07 移动小球 | [186](examples/07-ball.vela) | [263](examples/07-ball.svg) | 77 |
| 08 鹈鹕骑行 | [23,470](examples/08-pelican.vela) | [25,114](examples/08-pelican.svg) | 1,644 |

表中按 Unicode 码点统计 [examples/](examples/) 里的配对文件，包括缩进、换行和注释。[复现统计](docs/usage.md#统计样例字符数)

不同图形省下的字符数取决于内容。小球示例中，元素名和属性名占了较大篇幅。鹈鹕示例中的羽毛轮廓、车架曲线和踩踏角度则需要大量路径与关键帧数据，这些值在两种写法中保持原样。

## 快速开始

在项目根目录用 Python 3.10 或更高版本运行以下命令。编译器只依赖标准库。

```bash
python3 -m vela examples/08-pelican.vela -o pelican.svg
```

用浏览器打开 `pelican.svg` 即可播放动画。

- [通用模型转换指南](docs/model-guide.md) — 让模型生成 VELA，或在 VELA 和 SVG 之间转换。
- [VELA 0.1 语法规范](docs/spec.md) — 查阅文法、位置参数表和命名空间规则。
- [编译器使用与测试](docs/usage.md) — 运行命令行工具、调用 Python 接口、检查引用和验证渲染结果。
