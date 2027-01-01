# VELA 三维动画

[English](README.md) · **简体中文**

| 月光水母 | 暮色灯塔 |
| :---: | :---: |
| [![深海中舒展伞盖的月光水母](moon-jelly.svg)](moon-jelly.svg) | [![落日余晖中的海岛灯塔](twilight-beacon.svg)](twilight-beacon.svg) |
| [VELA 源码](moon-jelly.vela) · [SVG 动画](moon-jelly.svg) | [VELA 源码](twilight-beacon.vela) · [SVG 动画](twilight-beacon.svg) |

**月光水母 · 8 秒**　用 Bézier 曲线勾勒伞盖，用 Catmull–Rom 曲线生成触须。四条口腕沿曲线扭转，`getFrameAt` 决定每个截面的朝向，`project` 将两侧边缘投影到画布上。半透明的 SVG 渐变让交叠的口腕透出不同颜色。

**暮色灯塔 · 12 秒**　用 `lathe` 旋转剖面生成塔身，按面组交替着色。用 `loft` 连接船身各层轮廓，用 `surface` 塑造鼓起的船帆。灯室里的三维点光源与画面中的光束共用一个旋转角度，让塔顶的明暗随扫光变化。

**单级行星减速器 · 14 秒**　旋转截面生成轴承和齿轮。八组零件沿轴线依次分离，标注在展开后淡入，随后零件原路复位。端视图复用主图的网格。齿廓和孔位经过简化，仅供示意。

[![行星减速器的分解、装配与端视图](planetary-reducer.svg)](planetary-reducer.svg)

[VELA](planetary-reducer.vela) · [SVG](planetary-reducer.svg)

**单级行星传动 · 8 秒**　内齿圈固定，太阳轮的转速是行星架的四倍，行星轮以行星架两倍的转速反向自转。齿形经过简化，用于演示转速关系。三个行星轮共用一条公转轨迹，各自绕轮心自转。

[VELA](planetary-drive.vela) · [SVG](planetary-drive.svg)

在仓库根目录运行 [VELA 命令行工具](../../docs/usage_CN.md#音画导出) 重新生成四份循环 SVG。加上 `--start 0` 可另存首帧。

```bash
vela export examples/3d/moon-jelly.vela -O1 --projection-digits 2 -o examples/3d/moon-jelly.svg
vela export examples/3d/twilight-beacon.vela -O1 --projection-digits 2 -o examples/3d/twilight-beacon.svg
vela export examples/3d/planetary-reducer.vela -O2 --projection-digits 2 -o examples/3d/planetary-reducer.svg
vela export examples/3d/planetary-drive.vela -O2 --projection-digits 3 -o examples/3d/planetary-drive.svg
vela export examples/3d/moon-jelly.vela -o moon-jelly.mp4
```
