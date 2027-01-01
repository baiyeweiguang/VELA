# 原生取帧与多版本协作

[English](scene.md) · **简体中文**

构建、验证和取帧都使用同一份 VELA 源码。把下面的程序保存为 `wave.vela`。

```vela
vela! 0.9;
params!(amp:ℝ[0,70]=40);
duration! 3s;
const speed=state.speed??2;
const radius=viewport.width>=640?5:6;
svg! "0 0 320 180" {
  rect! 0 0 320 180 fill=#132943;
  for (let i=0; i<16; i++) {
    const y=90+amp*Math.sin(time*speed+i*.4);
    circle! $(10+i*20-camera.eye[0]) $y $radius fill=#ffbe55;
  }
}
```

```sh
vela check wave.vela
vela export wave.vela -o frame.png --start .75 --viewport 640,360
vela export wave.vela -o part.png --start .75 --viewport 640,360 --roi 128,64,256,128
vela export wave.vela -o pose.svg --start .75 --viewport 640,360
vela export wave.vela -o game.png --start .75 --state '{"speed":3}' --camera '{"eye":[4,0,10]}'
vela export wave.vela -o wave.mp4 --fps 30
```

`time` 是观察时刻，单位为秒。`duration! 3s;` 只给出默认播放时长。用 `vela build wave.vela` 生成可重复观察的 `build/wave.vprog`。导出 SVG 时，显式传入 `--start 0` 可取首帧，省略时间则优先生成精确轨道，必要时自动采样。MP4 用 FFmpeg 编码原生帧，每帧在 `start + i/fps` 求值。

每次观察固定以下只读输入，嵌套对象和数组也只读。

| 输入 | 含义 |
| --- | --- |
| `state` | 宿主通过 `--state` 传入的 JSON 对象，默认 `{}`。例中修改 `speed` 即可改变波速。 |
| `camera` | 通过 `--camera` 传入的 JSON 对象。可读 `eye`、`target`、`up`、`near`、`far`。显式传入的字段覆盖对应的三维相机设置。例中用视点的横坐标平移圆点。 |
| `viewport.width`、`viewport.height` | 完整视口的像素宽高。用 `--viewport 宽,高` 指定。导出 SVG 时也可用于表达式。 |

`--roi x,y,width,height` 在视口左上角起算，用设备像素裁剪 PNG 或 MP4，保留整帧的相机和采样网格。SVG 始终覆盖整个场景。原始帧采用预乘 sRGB RGBA8，PNG 使用非预乘透明度。

原生渲染支持基本图形、路径、变换、渐变、文字、内嵌位图、图案、标记、裁剪、蒙版、滤镜、静态 CSS 和常用 SVG 动画。文字外观取决于宿主字体。滤镜或图片可能需要先绘制完整视口再裁剪。脚本、外部资源、`foreignObject`、CSS 动画等超出原生取帧范围。

## 在 Python 中复用版本

```python
from pathlib import Path
from vela import Compiler

source = Path("wave.vela").read_text(encoding="utf-8")
a = Compiler(source).compile(target="program")
b = a.revise(source.replace("#ffbe55", "#77ddff"))
view = dict(viewport=(640, 360), roi=(128, 64, 256, 128), at=(3, 4))
old, _ = a.evaluate("frame", **view)
png, info = b.evaluate("png", bindings={"amp": 32}, state={"speed": 3},
                       camera={"eye": [4, 0, 10]}, **view)
Path("part-b.png").write_bytes(png)
print(b.compile_stats, info["stats"])
```

`Compiler(source).compile()` 返回 SVG 字节。选择 `program` 可以在多次观察间保留编译好的指令。内存模块通过 `modules={"lib.vela": text}` 提供。`bindings` 对应数值型 `params!`。替换源码或提交相对原版本的多段 UTF-8 字节补丁，会创建一个新版本。原版本仍然可用，多个线程可以并发查询同一版本。

`compile_stats` 记录解析和指令复用量，查询统计记录场景实例化和光栅化工作量。对于可以证明边界的纯数值循环，局部取帧能直接跳过整段实例。边界无法确定时，编译器按原顺序计算相关实例。

### 检查单帧姿态或试听片段

```python
from vela import Compiler

rev = Compiler("""vela! 0.9; import {sample} from "std:audio"; svg! "0 0 64 64" {
  g! id=bike transform="translate(5 10)" { circle! $(time+2) 4 1 id=hub; }
  sound! $(sample(Array.from({length:2*sampleRate},(_,i)=>.2*Math.sin(440*2*Math.PI*i/sampleRate))));
}""").compile(target="program")
_, pose = rev.evaluate("inspect", at=1, object="bike.hub")
_, check = rev.evaluate("verify", at=1, object="bike.hub", expect={"center":[8,14]})
assert check["proved"], check["counterexample"]
wav, info = rev.evaluate("wav", at=(1, 4), duration=(1, 2))
```

指定对象后，直接读取该时刻的 Scene IR，无需光栅化或导出 SVG。重名时用完整分组路径。`origin` 是入口源码字节偏移。`kind`、`transform`（世界矩阵）和 `opacity`（局部透明度）描述生成的节点。圆、椭圆和直角矩形还提供变换后的 `center` 和几何包围盒 `bounds`，格式为 `[x,y,宽,高]`，不含描边、裁剪与遮挡。纯色 `fill` 返回未预乘的 RGBA8，无填充时为 `"none"`。组和路径没有默认中心。矢量层只提供 ID、来源和节点类型。`expect` 对给定字段逐项做精确比较，字段不可测时给出诊断。实际可见性和导出文件需分别检查像素和交付契约。

## JSON Lines 协议

启动 `vela serve --stdio`，由宿主复用连接。每行一个 UTF-8 对象，`id` 为连接内唯一字符串。按依赖等待上一步的句柄，其余请求可并发提交，按 `id` 匹配乱序响应。下面假设得到 `r0`、`r1` 和 `b0`。

```jsonl
{"v":1,"id":"a","op":"open","entry":"main.vela","files":{"main.vela":"vela! 0.9; svg! \"0 0 64 64\" {rect! 0 0 64 64 fill=#112233;}"}}
{"v":1,"id":"b","op":"revise","base":"r0","patch":[{"path":"main.vela","replace":"vela! 0.9; svg! \"0 0 64 64\" {rect! $(state.x??0) 0 64 64 fill=#335577;}"}]}
{"v":1,"id":"c","op":"evaluate","rev":"r1","bindings":{},"query":{"kind":"frame","at":[0,1],"state":{"x":2},"viewport_px":[64,64],"roi_px":[8,8,16,16]}}
{"v":1,"id":"d","op":"read_blob","blob":"b0","offset":0,"length":1024}
{"v":1,"id":"e","op":"release","blob":"b0"}
{"v":1,"id":"f","op":"release","rev":"r1"}
{"v":1,"id":"g","op":"release","rev":"r0"}
```

- `frame` 返回预乘像素的句柄。`read_blob` 每次最多读取 256 KiB，`data` 为 Base64。帧和修订独立释放。用 `cancel` 和 `target` 取消指定等待者。
- `inspect` 返回与区域相交的候选对象、入口字节偏移和保守边界。候选不表示实际像素贡献。
- `verify` 加 `rgba:[51,85,119,255]` 检查指定区域每个像素，失败给出首个反例。证据包含输入摘要与实际检查域，仅对该时刻和区域有效。源码里的 SVG 交付契约另用 `vela check`。
- `inspect` 可传 `object:"bike.hub"`。`verify` 同时传 `object:"bike.hub"` 与 `expect:{"center":[8,14]}`。视口可用于绑定表达式，省略 `roi_px` 和 `rgba`。
- `export` 加 `format:"wav"`，使用有理数 `at` 与正数 `duration`，如 `[1,2]` 表示半秒。按绝对时间定位采样，重叠区间可以复用音频块。
- `export` 加 `format:"png"` 或 `format:"svg"` 返回编码产物。可在 `query` 中传入 `state`、`camera` 对象。SVG 接受 `viewport_px`，不接受 `roi_px`。
- 服务只读项目文件映射，不启动用户脚本。一个引擎属于同一信任域。宿主负责鉴权、复用传输和合并源码。服务有界排队，内存额度按逻辑数据和缓冲估算。

实现与测量见 [工程说明](internals.md)。
