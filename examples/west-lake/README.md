# 湖心晚照

[VELA 源码](west-lake.vela) · [SVG 动画](west-lake.svg)

镜头用 24 秒绕湖心亭一周。VELA 在编译时采样 144 个相机位置，计算建筑和乌篷船的投影、遮挡与灯笼在水面的反光。远山和近岸分层移动，水波通过 SVG 位移滤镜扰动倒影。生成的 SVG 可独立播放。

## 重新编译

在仓库根目录运行以下命令。逐帧计算几何遮挡和反射需要提高执行步数与累计分配预算。投影坐标保留两位小数。

```bash
python -m vela compile examples/west-lake/west-lake.vela \
  --strict-refs --projection-digits 2 \
  --max-steps 100000000 --max-allocation 2147483648 \
  -o west-lake.svg
```

在浏览器中打开生成的 `west-lake.svg`。检查构图时，可以将源码开头的 `N=144` 改为 `N=48`。亭子有六个相同的开间，采样数应取 6 的倍数。
