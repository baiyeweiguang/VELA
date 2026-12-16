# 用 `std:3d` 绘制 SVG 动画

[English](README.md) · **简体中文**

| 月光水母 | 暮色灯塔 |
| :---: | :---: |
| [![深海中舒展伞盖的月光水母](moon-jelly.svg)](moon-jelly.svg) | [![落日余晖中的海岛灯塔](twilight-beacon.svg)](twilight-beacon.svg) |
| [VELA 源码](moon-jelly.vela) · [SVG 动画](moon-jelly.svg) | [VELA 源码](twilight-beacon.vela) · [SVG 动画](twilight-beacon.svg) |

**月光水母 · 8 秒**　用 Bézier 曲线勾勒伞盖，用 Catmull–Rom 曲线生成触须。四条口腕沿曲线扭转，`getFrameAt` 决定每个截面的朝向，`project` 将两侧边缘投影到画布上。半透明的 SVG 渐变让交叠的口腕透出不同颜色。

**暮色灯塔 · 12 秒**　用 `lathe` 旋转剖面生成塔身，按面组交替着色。用 `loft` 连接船身各层轮廓，用 `surface` 塑造鼓起的船帆。灯室里的三维点光源与画面中的光束共用一个旋转角度，让塔顶的明暗随扫光变化。

用浏览器打开 SVG 即可播放。要从源码重新生成动画，请在仓库根目录安装 [C++ 扩展](../../docs/std-3d_CN.md#安装与检查) 并编译。

```bash
python -m pip install ./native
python -m vela compile examples/3d/moon-jelly.vela -O1 --projection-digits 2 -o examples/3d/moon-jelly.svg
python -m vela compile examples/3d/twilight-beacon.vela -O1 --projection-digits 2 -o examples/3d/twilight-beacon.svg
```
