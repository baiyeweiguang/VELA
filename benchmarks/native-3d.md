# VELA 三维编译性能与一致性验证

本次对照基于提交 `5e3dbfdc57a47156951406aeae9ba2f4e2715c87`。Linux x86-64，AMD EPYC 7763，glibc 2.41，CPython 3.12.14，GCC 14.2.0，Release 构建，编译参数为 `-O3 -fno-fast-math -ffp-contract=off`。

**三个动画案例的端到端提速为 9.39 至 21.10 倍。** 五个三维案例的三维阶段都超过了 3 倍目标。两个静态环面端到端分别提速 1.77 倍和 1.87 倍，未达到 2 倍目标。

## 端到端编译

时间列为中位数 ± 中位绝对偏差（MAD），单位为毫秒。峰值常驻内存（RSS）按 Python / C++ 排列，单位为 MiB。两个后端输出的字节数和路径数一致。

| 案例 | Python（ms） | C++（ms） | 端到端提速 | 三维阶段提速 | SVG 字节 | path 数 | 峰值 RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| branches | 18.38 ± 1.92 | 14.84 ± 1.17 | — | — | 9,057 | 0 | 17.7 / 17.7 |
| orbit-small | 618.67 ± 14.60 | 65.86 ± 4.06 | 9.39× | 22.22× | 253,178 | 14 | 19.5 / 20.9 |
| torus-hidden-static | 243.74 ± 11.65 | 137.97 ± 2.62 | 1.77× | 6.63× | 12,898 | 1 | 20.0 / 20.1 |
| torus-hidden-dense | 1069.73 ± 91.89 | 572.33 ± 45.87 | 1.87× | 8.15× | 47,562 | 1 | 26.9 / 23.3 |
| torus-hidden-orbit | 2597.53 ± 55.45 | 175.78 ± 4.17 | 14.78× | 41.58× | 313,742 | 1 | 21.7 / 21.4 |
| torus-solid-orbit | 6228.29 ± 421.82 | 295.17 ± 18.69 | 21.10× | 40.09× | 347,605 | 2 | 21.8 / 21.5 |

`branches` 是二维对照组，两个进程均未加载扩展。其耗时差不能解释为原生加速。`orbit-small` 直接使用仓库的 120 次采样示例。两个静态环面分别为 576 面和 2,304 面。两个环面动画均为 576 面、360° 环绕、24 次采样，分别绘制隐藏线和不透明实体。

## 三维阶段明细

下表所有数字均为毫秒，各列取独立中位数。三维合计先在每轮内相加再取中位数。C++ 模式仍由 Python 执行场景收集和 SVG 装配。

| 案例 | Python 三维合计 | C++ 三维合计 | 收集 | 打包 | C++ 内核 | 解包 | 装配 | Python 参考内核 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| orbit-small | 588.740 | 26.499 | 1.022 | 0.061 | 18.451 | 0.648 | 6.311 | 582.659 |
| torus-hidden-static | 106.094 | 16.013 | 12.683 | 0.397 | 1.973 | 0.078 | 0.217 | 92.608 |
| torus-hidden-dense | 549.410 | 67.449 | 52.974 | 2.296 | 10.486 | 0.444 | 0.540 | 486.810 |
| torus-hidden-orbit | 2472.737 | 59.473 | 11.815 | 0.363 | 43.207 | 0.127 | 2.897 | 2452.849 |
| torus-solid-orbit | 6092.859 | 151.988 | 14.462 | 0.432 | 132.216 | 0.374 | 4.123 | 6075.401 |

### 静态场景的剩余开销

静态环面先用 VELA 双层循环构造顶点和面索引，再进入 `!space3d`。在 2,304 面案例中，原生内核只占约 10.5 ms，整个三维阶段约 67.4 ms，端到端约 572.3 ms。主要耗时发生在场景提交给三维内核之前。

另行用 cProfile 对强制 C++ 的静态案例各执行一次。576 面和 2,304 面的 `Runtime.loop` 累计时间分别占编译时间约 89% 和 91%，主要为表达式求值、构造数组和函数调用。2,304 面案例中 `Runtime.eval` 计入递归共调用 249,444 次。上述分析单独执行，未混入基准计时。这个瓶颈适合从解释器执行效率入手。

## 验证方法

- [计时脚本](compile_3d.py)为每个案例的两个后端分别启动新进程，固定 `seed=42`、投影精度 6、严格引用检查和默认预算。两个进程各预热一次，每轮交替先后顺序，各记录五次。端到端从构造 `Compiler` 到获得完整 SVG 字节。进程启动、首次导入与第一次编译另记。峰值 RSS 取首次编译后的 Linux `VmHWM`，包含解释器。
- 计时强制指定 `python` 或 `cpp`，校验实际使用的后端和 Release 标记。六组均无差异，核对了输入和输出 SHA-256、字节数、路径数、步数、随机调用数和逻辑分配。详见[逐次记录、启动开销和环境信息](results/compile-3d-linux.json)。
- 强制 C++ 后端在 Chromium 156.0.8078.79 对照了 28 个案例、111 个采样画面，最大 RGB 差值均为 0。[渲染记录](results/native-3d-render.json)与原 Python 基线相同。此结论仅覆盖所列场景、采样时刻与该浏览器。
- 公开接口的[差分测试](../tests/test_native3d.py)核对 SVG、来源与事件顺序、预算、取消、失败事务、拓扑和动画。[绑定测试](../tests/test_native_binding.py)单独检查十进制舍入、异常载荷、首尾帧复用和输入内存的所有权。

## 《湖心晚照》补充对照

使用仓库的 [west-lake.vela](../examples/west-lake.vela)，主镜头保留 144 次采样。两个空间块合计实际计算 169 帧。沿用示例的两位投影精度、默认预算、严格引用检查和种子 42。每个后端各在独立进程中编译一次，此项不参与上表五轮统计。

| 时间 | Python | C++ |
| --- | ---: | ---: |
| 完整编译 | 82.33 s | 36.99 s |
| 三维内核 | 45.38 s | 0.98 s |

本次完整编译约提速 **2.23 倍**。两个后端均与仓库 SVG 逐字节一致，共 4,273,662 字节、66,360,971 步、905,190,716 字节逻辑分配。仅看三维内核会高估整份作品的加速幅度，空间块外的 VELA 计算仍占用大部分时间。见[完整记录](results/native-3d-west-lake.json)。

在仓库根目录运行以下程序可复查作品和计数。正式对照时分别在新进程中执行两种模式。

```python
from pathlib import Path
from time import perf_counter
from vela import Compiler

src = Path("examples/west-lake.vela").read_text(encoding="utf-8")
for mode in ("python", "cpp"):
    vm = Compiler(src, backend3d=mode, profile3d=True, projection_digits=2,
                  strict_refs=True, seed=42)
    start = perf_counter()
    svg = vm.compile()
    elapsed = perf_counter() - start
    assert svg == Path("examples/west-lake.svg").read_bytes()
    info = vm.manifest(svg)["backend3d"]
    assert info["used"] == mode
    print(mode, elapsed, info, vm.steps, vm.allocated)
```

## 平台与复现

- Linux x86-64 的 CPython 3.10.22 和 3.12.14 均独立构建、安装并加载 Release wheel。测试时只复制测试和数据到独立目录，两套环境各通过 64 项三维及绑定测试。另一个仅安装主包的 CPython 3.12 环境通过 49 项，其余 15 项依赖扩展，按条件跳过。
- Linux CPython 3.12 的完整回归在强制 Python 和强制 C++ 模式下均通过。扩展相关测试会显式切换后端做对照。分词测试使用可选依赖 tiktoken 0.14.0。另以单个大网格验证无取消回调时的 Python 信号响应，内核返回中断和已消耗的计数。
- Windows x64 已在 Linux 上用 Zig 0.14.1 / Clang 19.1.7、官方 CPython 3.12.10 开发文件及 pybind11 3.1.0 交叉编译全部六个 C++ 源文件，链接生成 PE32+ 扩展并核对 `python312.dll` 依赖和 `PyInit__vela_native3d` 导出。这个产物仅用于构建检查。Windows MSVC、wheel 安装与实际执行尚未验证。
- macOS 尚未实际构建或运行。跨平台 CI 已配置，未在此次本地验证中运行。对外分发的 manylinux wheel 也需经对应构建环境验证。当前本地 Linux wheel 仅适用于兼容的 x86-64 系统与指定 CPython 版本。

按[安装与检查](../docs/native-3d.md)准备环境后，在仓库根目录运行以下命令。

```sh
python benchmarks/compile_3d.py --out .cache/compile-3d.json
python -m unittest tests.test_native3d tests.test_native_binding tests.test_projection tests.test_space tests.test_visibility
```
