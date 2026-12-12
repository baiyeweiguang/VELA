# VELA

**VELA 是一种面向通用大模型的紧凑视觉语言，在保留 SVG 完整表达能力的同时，减少直接生成 SVG 时的语法冗余。**

画一个圆只需给出圆心和半径。画一圈刻度时，模型还可以直接写出角度与长度的计算规则。VELA 0.2 在编译时执行这些规则，把变量、函数、循环和宏展开为普通 SVG。浏览器照常处理其中的动画、样式和脚本。

## 鹈鹕的海岸骑行

<img src="examples/08-pelican.svg" alt="系着红围巾的白鹈鹕沿海岸骑自行车，远处有帆船和灯塔" width="560">

这段动画每 4.8 秒循环一次。鹈鹕踩踏 3 圈，车轮滚动 4 圈，围巾随风摆动。眨眼时有 10 个关键帧，只有两条不同的眼睛轮廓。用两个字符串和一个数组就能保留每帧的路径、顺序和时间。[查看眨眼源码](examples/programs/blink.vela)

| 同一段鹈鹕动画 | Unicode 字符 | o200k_base Token |
| --- | ---: | ---: |
| [参考 SVG](examples/08-pelican.svg) | 25,114 | 11,274 |
| [易读 VELA](examples/08-pelican.vela) | 23,573 | 10,429 |
| [精确优化 VELA](benchmarks/optimized/08-pelican.vela) | 19,568 | 9,070 |

优化版包含所有定义，比这份 SVG 少 **2,204 Token，约 19.5%**。8 组样例分别计数后求和，从 13,375 降到 10,777，整体节省 19.4%。这是裸源码在固定样本上的测量。模型请求还会包含任务、指南和其他上下文。[四种分词器的逐例结果与计数方法](docs/benchmarks.md)

## 写一段动画

```vela
!vela 0.2;
svg "0 0 300 150" {
  circle 30 60 20 fill=red {
    animate cx from=30 to=270 dur=3s repeatCount=indefinite;
  }
  text 150 130 text-anchor=middle {
    !text "Moving ball";
  }
}
```

`circle` 的位置参数依次为 `cx cy r`，`animate` 的第一个参数是 `attributeName`。其他属性直接写成 `名称=值`。22 种常用元素支持位置简写，任意元素都可使用具名属性。[查看小球 SVG](examples/07-ball.svg)

## 用一条规则画 60 根刻度

```vela
!vela 0.2;
macro ticks(n,radius) {
  for (let i=0;i<n;i++) {
    const angle=360*i/n;
    const length=i%5===0 ? 12 : 5;
    line 0 $radius 0 $(radius-length)
      transform=$("rotate("+angle+")") stroke=black;
  }
}
svg "-100 -100 200 200" { ticks(60,90); }
```

`$radius` 插入一个变量，`$(radius-length)` 插入计算结果。宏原位生成 60 个 `line`，每 5 根加长一根。[查看编译结果](examples/programs/ticks.svg) · [递归树枝](examples/programs/branches.vela) · [曲线细分](examples/programs/curve.vela)

## 快速开始

在仓库根目录使用 Python 3.10 或更新版本。普通编译只依赖标准库。

```bash
python -m vela compile examples/08-pelican.vela -o pelican.svg
python -m vela check examples/programs/branches.vela --strict-refs
python -m vela import-svg examples/01-basics.svg -o basics.vela
python -m vela fmt basics.vela --compact -o compact.vela
```

优化和测量需要安装可选依赖并下载分词数据。

```bash
python -m pip install '.[bench]'
python -m vela bench prepare
python -m vela optimize examples/08-pelican.vela --encoding o200k_base -o optimized.vela
```

## 样例和文档

| 主题 | VELA | SVG |
| --- | --- | --- |
| 渐变与复用 | [源码](examples/01-basics.vela) | [图形](examples/01-basics.svg) |
| SMIL 事件与运动 | [源码](examples/02-smil.vela) | [动画](examples/02-smil.svg) |
| CSS 动画 | [源码](examples/03-css.vela) | [动画](examples/03-css.svg) |
| 混合文本与命名空间 | [源码](examples/04-text-foreign.vela) | [图形](examples/04-text-foreign.svg) |
| 滤镜与前向引用 | [源码](examples/05-filter.vela) | [图形](examples/05-filter.svg) |
| 路径运动与脚本 | [源码](examples/06-script.vela) | [动画](examples/06-script.svg) |
| 移动小球 | [源码](examples/07-ball.vela) | [动画](examples/07-ball.svg) |
| 鹈鹕骑行 | [源码](examples/08-pelican.vela) | [动画](examples/08-pelican.svg) |

[模型短指南](docs/model-guide.md) · [语法规范](docs/spec.md) · [基础 API](docs/api.md) · [命令行和 Python 接口](docs/usage.md) · [Token 基准报告](docs/benchmarks.md)
