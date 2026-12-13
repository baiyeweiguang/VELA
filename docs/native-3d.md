# VELA 三维编译加速

`vela-svg-native` 为 VELA 0.3 提供可选的 C++20 三维内核。它适用于网格消隐、可见轮廓和相机动画。原有 `.vela` 文件可以直接使用。输出仍为标准矢量 SVG，动画使用原有的 SMIL 结构。纯二维文档不会加载原生扩展。

## 安装与检查

主包只依赖 Python 3.10 或更高版本。以下命令在仓库根目录、同一个 Python 虚拟环境中执行。

```sh
python -m pip install .
python -m pip install ./native
python -m vela compile examples/orbit.vela --3d-backend cpp -o orbit.svg --manifest orbit.json
```

第二条命令从源代码构建扩展。当前主包使用 `vela-svg-native` 0.1.1 的场景接口。已安装 0.1.0 的环境也需要重新执行这条命令。已有 wheel 时，把 `./native` 换成与操作系统、CPU 架构及 CPython 次版本匹配的 `.whl` 文件路径即可。安装 wheel 不需要编译工具、NumPy、GPU 或显示服务器。主包和原生扩展分别打包，扩展的版本号独立于语言版本。

源码构建需要 Python 开发头文件、CMake 3.18 以上版本和支持 C++20 的编译器与标准库。pip 的隔离构建会安装 scikit-build-core 和 pybind11，并按需安装 CMake 与 Ninja。

| 平台 | 从源码构建 |
| --- | --- |
| Windows x64 | 建议使用 Visual Studio 2022 Build Tools 的“使用 C++ 的桌面开发”工作负载，包含 MSVC v143 和 Windows SDK。在 x64 Native Tools Command Prompt 中运行安装命令。 |
| Linux x86-64 | 可用 GCC 14 或具备同等 C++20 标准库支持的 Clang。Debian 系统可安装 `build-essential` 和对应版本的 Python 开发包。 |
| macOS Apple Silicon / Intel | 安装近期的 Xcode Command Line Tools。确保 Python 与编译目标架构一致。 |

查看 `orbit.json` 中的 `backend3d.used`。值为 `cpp` 表示这次编译确实使用了原生内核。`build_info` 给出扩展版本、编译器、优化选项和构建类型。

## 选择后端

`compile`、`check`、`steps` 支持 `--3d-backend`。Python 接口支持 `backend3d`。显式参数优先于环境变量 `VELA_3D_BACKEND`，两者均未指定时使用 `auto`。

| 选项 | 遇到第一个三维场景时的行为 |
| --- | --- |
| `auto` | 优先使用 C++。只在没有安装扩展时选择 Python。 |
| `python` | 强制使用 Python 参考实现，跳过原生扩展加载。 |
| `cpp` | 强制使用 C++。找不到扩展会报 `E_BACKEND`。 |

已安装的扩展如果缺少动态库、接口版本不匹配或初始化失败，`auto` 和 `cpp` 都会报错。原生执行失败后不会切换到 Python 重算。出现加载问题时，可用 `python -m pip show vela-svg-native` 检查安装位置，并在同一解释器里重新安装匹配的版本。

```python
from pathlib import Path
from vela import Compiler

source = Path("examples/visibility.vela").read_text(encoding="utf-8")
vm = Compiler(source, backend3d="cpp", profile3d=True, seed=42)
svg = vm.compile()
info = vm.manifest(svg)["backend3d"]
assert info["used"] == "cpp"
print(info["counters"], info["timings"])
```

清单保留 `backend` 和 `step_version`。新增的 `backend3d` 记录请求值 `requested`、实际选择 `used`、`build_info` 和 `counters`。没有执行三维场景时 `used` 为 `null`。`counters` 统计场景数、实际计算的帧数以及采样阶段消耗的步数和逻辑分配字节数。整周动画最后一个时间点复用首帧，不重复计入帧数。只有显式开启 `profile3d=True` 才记录分阶段耗时，单位为秒。

## 执行与诊断

| 阶段 | 工作内容 |
| --- | --- |
| `collect` | Python 依次执行空间块内的 VELA 程序，完成参数校验、世界变换、光照着色、样式和来源记录。随机数与宏只在收集阶段执行一次。 |
| `pack` | 每个空间块调用一次 `render_scene`。相机环绕最多传入 2,048 组正弦和余弦系数。绑定检查类型、索引、范围和复制上限，把数值与拓扑复制到 C++ 自有缓冲区。 |
| `kernel` | 计算所有相机采样、透视或正交投影、裁剪、BVH 遮挡候选、线段与面片可见性、解析椭圆与可见弧、边界连接、简化和坐标格式化。 |
| `unpack` | 把已格式化的路径、锚点、解析图元属性及帧索引转换为原有的输出通道。 |
| `assemble` | Python 按原顺序生成元素和 ID、处理样式与引用、选择连续或离散动画、提交整个空间块。 |

Python 后端复用相同的收集和装配逻辑，`pack`、`unpack` 均为零。五个阶段的和是三维耗时。解析源码、空间块外的 VELA 计算以及最终 XML 序列化等也计入端到端耗时。

`Math.sin`、`Math.cos`、三维旋转和环绕相机共用定点角度约简和统一的舍入顺序。相机系数随场景一次性传入，C++ 在内核中构造各帧的相机和投影。其他超越函数仍可能受平台数学库的末位舍入影响。

原生内核串行运行，计算期间释放 GIL。长循环定期短暂获取 GIL 检查 Python 信号和取消回调，单个静态帧内也能取消。取消返回 `E_BUDGET`，回调主动抛出的异常原样传播。步数、累计分配和字符串限制沿用原有计费规则。成功和失败都会回写已消费的计数。逻辑分配预算与进程实际内存峰值分开统计。

几何错误沿用 `E_3D`。原生错误通过来源编号还原场景、相机或图元的位置及宏调用栈，诊断可附带从零开始的帧号 `frame`。原生内核不修改文档。所有帧计算并组装成功后才一次提交空间块，失败时不会留下部分节点、引用或完成事件。

## 构建与复测

```sh
python -m pip wheel --no-deps --wheel-dir wheelhouse .
python -m pip wheel --no-deps --wheel-dir wheelhouse ./native
```

将两个 wheel 安装到新虚拟环境，在仓库目录外运行 `python -I -c "import vela, _vela_native3d as n; print(vela.__file__, n.__file__, n.build_info())"` 检查来源。开发环境也可执行 `python -m pip install -e . -e ./native`，修改 C++ 后重新安装扩展。

```sh
VELA_3D_BACKEND=python python -m unittest discover -v
VELA_3D_BACKEND=cpp python -m unittest discover -v
VELA_3D_BACKEND=cpp python -m tests.render
python benchmarks/compile_3d.py --out .cache/compile-3d.json
```

以上环境变量写法适用于 Bash。PowerShell 中先运行 `$env:VELA_3D_BACKEND = "cpp"` 或设置为 `"python"`，再分别运行相应的 Python 命令。浏览器对照和可选分词测试所需依赖见[编译器使用说明](usage.md)。性能脚本只需主包和 Release 扩展。

[跨平台 CI](../.github/workflows/native-3d.yml) 分开验证纯 Python 环境与安装后的扩展。原生矩阵包含 Windows x64、Linux x86-64 和 macOS 两种架构，各构建 CPython 3.10、3.12 的 wheel。Linux CI 目标为 manylinux_2_28，macOS 部署目标为 14.0。每个系统和 Python 版本组合独立运行测试，逐字节检查示例 SVG，并比较同机两种后端的输出、动画、步骤事件和预算计数。

本次在 Linux 上的测量结果、平台验证范围及限制见[三维性能与一致性报告](../benchmarks/native-3d.md)。
