# 盐风 · Saline

一只白鹈鹕沿退潮后的海滩骑车。全片 10 秒，1920 × 1080，24 fps，48 kHz 立体声。画面和声音均由 VELA 生成，无需外部素材。

## 导出

在仓库根目录使用当前版本的 [原生扩展](../../native/) 和编译器。作品约需 3.84 亿步，以下命令为音画合成预留了额外预算。海浪与水滴使用循环动画，导出播放器时取前 10 秒。

```sh
python -m pip install ./native
python -m vela export examples/saline/main.vela --backend cpp --max-steps 800M -O1 --duration 10 -o build/Saline.html
```

浏览器实时播放的流畅度取决于设备的 SVG 滤镜性能。制作视频时可以分别导出完整动画和混音。

```sh
python -m vela export examples/saline/main.vela --backend cpp --max-steps 800M -O1 --strict-svg --strict-refs --format assets -o build/Saline
```

在 1920 × 1080 的浏览器视口中打开 `build/Saline.svg`，暂停 SVG 动画，依次在 `i / 24` 秒截图，帧号从 0 到 239。以 24 fps 编码，与 `build/Saline.wav` 封装为视频。镜头、光影、景深、调色和音量增益都已包含在导出结果中。

## 作品结构

| 文件 | 内容 |
| --- | --- |
| [main.vela](main.vela) | 合成画面和声音。沿轮胎接地线投射阴影与倒影，为四个镜头设置景深与构图。 |
| [rider.vela](rider.vela) | 鹈鹕、羽毛、自行车与踏板联动。用 11 个转角采样模拟辐条在曝光期间的运动。 |
| [cape.vela](cape.vela) | 灯塔、帆船、海鸥和相机轨迹。第 80、120、162 帧分别切入车轮、面部和拉远镜头。 |
| [sky.vela](sky.vela) | 夕阳、云层和多层山崖。 |
| [ocean.vela](ocean.vela) | 海面、风浪、漂移的反光和随时间进退的泡沫线。 |
| [sand.vela](sand.vela) | 分层移动的湿沙、轮胎压痕和夕阳反光。轮胎下方的沙面每秒移动 1060 像素。 |
| [tide.vela](tide.vela) | 用 `std:audio` 合成海浪、传动与轮胎声、车铃、鸥鸣和拨弦，用 `!sound` 编排在第 0 到 4 轨。 |
