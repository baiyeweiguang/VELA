# VELA 编译加速

[English](native-3d.md) · **简体中文**

`vela-svg-native` 提供编译期计算虚拟机、三维内核和可选的[音频内核](usage_CN.md#音画导出)。虚拟机与三维后端可独立选择。导入 `std:3d` 需要 C++ 三维内核。基础三维图元和 `camera.project` 可以直接在纯 Python 环境运行。

## 安装与检查

主包只依赖 Python 3.10 或更高版本。以下命令在仓库根目录、同一个 Python 虚拟环境中执行。

```sh
python -m pip install .
python -m pip install ./native
python -m vela compile examples/orbit.vela --backend cpp --3d-backend cpp -o orbit.svg --manifest orbit.json
```

第二条命令从源代码构建扩展。当前源码对应 `vela-svg-native` 0.5.0，三维接口版本为 7，计算虚拟机接口版本为 2。升级时请在同一环境重新安装 `./native`。已有 wheel 时，把 `./native` 换成与操作系统、CPU 架构及 CPython 次版本匹配的 `.whl` 文件路径即可。安装 wheel 不需要编译工具、NumPy、GPU 或显示服务器。主包和原生扩展分别打包，扩展的版本号独立于语言版本。

源码构建需要 Python 开发头文件、CMake 3.18 以上版本和支持 C++20 的编译器与标准库。pip 的隔离构建会安装 scikit-build-core 和 pybind11，并按需安装 CMake 与 Ninja。

| 平台 | 从源码构建 |
| --- | --- |
| Windows x64 | 建议使用 Visual Studio 2022 Build Tools 的“使用 C++ 的桌面开发”工作负载，包含 MSVC v143 和 Windows SDK。在 x64 Native Tools Command Prompt 中运行安装命令。 |
| Linux x86-64 | 可用 GCC 14 或具备同等 C++20 标准库支持的 Clang。Debian 系统可安装 `build-essential` 和对应版本的 Python 开发包。 |
| macOS Apple Silicon / Intel | 安装近期的 Xcode Command Line Tools。确保 Python 与编译目标架构一致。 |

上述命令生成的 `orbit.json` 中，`vm.used`、`backend3d.used` 和 `backend3d.stdlib` 应均为 `cpp`，分别对应虚拟机、基础三维后端和建模标准库。

使用 C++ 计算后端时，`vm.version` 给出已加载的扩展版本。`vm.capabilities.numeric_call` 表示普通函数调用能否进入数值引擎，`vm.capabilities.sincos` 表示是否提供原生正弦和余弦计算。实际命中情况见[数值计算优化](usage_CN.md#数值计算优化)。

## 选择后端

| 执行阶段 | 命令行选项 | Python 参数 | 环境变量 | 默认值 |
| --- | --- | --- | --- | --- |
| 编译期计算 | `--backend` | `backend` | `VELA_BACKEND` | `python` |
| `!space3d` 与 `camera.project` | `--3d-backend` | `backend3d` | `VELA_3D_BACKEND` | `auto` |

`compile`、`export`、`build`、`check`、`steps`、`render`、`diff` 都接受这两个选项。显式指定的值优先于环境变量。`python` 使用参考实现，`cpp` 强制加载对应的原生模块，`auto` 仅在模块未安装时使用 Python。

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

清单中的 `backend3d.requested` 和 `backend3d.used` 分别记录基础三维后端的请求值与实际选择，尚未选择时 `used` 为 `null`。导入 `std:3d` 时，`backend3d.stdlib` 为 `cpp`。构建信息和计数见 `build_info` 与 `counters`。

`counters` 统计场景数、原始采样帧数 `frames`、遮挡细化的额外帧数 `refinement_frames`（仅在补采样时出现），以及采样阶段消耗的步数和逻辑分配字节数。执行过 `std:3d` 或 `camera.project` 时，`model_calls` 记录调用次数。增量编译复用结果时也会恢复该计数。整周动画最后一个时间点复用首帧，不重复计入帧数。开启 `profile3d=True` 会额外记录分阶段耗时（秒）和 `backend3d.parallel_frames`（实际并行完成的原始帧和补采样帧总数）。

重复绘制网格时，C++ 后端在当前空间内比较面的索引序列和逻辑边。匹配时复用拓扑，顶点和矩阵也相同时复用变换后的顶点。每次绘制仍独立计算材质和可见性。缓存只保留最近加入的 16 种拓扑，编译期修改嵌套数组时会比较实际内容。启用取消回调时跳过这项缓存。

发生复用时，`counters.topology_hits` 计入复用拓扑的次数，其中 `vertex_hits` 计入同时复用顶点的次数。命中仍按原顺序扣除逻辑预算。轮廓筛选在一批帧内共享网格邻接关系和静态法线。相机变化时重算视轮廓，图元变换时更新相关法线。

## 编译期计算

Python 解析器生成同一棵语法树。参考解释器直接执行语法树，C++ 虚拟机按需编译语句块和表达式，缓存仅在本次编译内有效。表达式使用带源码偏移的栈指令，分支和可选链通过跳转跳过未选中的操作。空值短路不会消耗被跳过的随机数或触发被跳过的赋值。

虚拟机执行运算、控制流、函数和宏调用。它与参考解释器共享 Python 数据对象、解构辅助函数、标准库、随机数生成器、节点提交和 XML 序列化。标准库回调回到当前虚拟机。计算期间持有 GIL，三维采样阶段独立释放 GIL。

数值计划将定长数组拆成标量寄存器，连续的 `dot`、`cross`、`normalize` 和基础算术可合并为一个 C++ 计算块。首次调用由虚拟机执行并计费。输入类型、长度、数值范围或剩余预算不满足条件时，回到原调用点执行。含字符串等混合操作的函数仍可由 C++ 虚拟机单独加速其中的向量调用。

语句块与 XML 嵌套使用显式栈。函数递归仍受 `--max-depth` 和宿主线程可用栈空间限制。超深表达式或递归可能在两个后端的不同位置触及宿主限制，诊断代码均为 `E_BUDGET`。

## 三维执行与诊断

入口或任一依赖文件导入 `std:3d` 时，链接器立即加载三维扩展。未调用导入的函数或使用空导入 `import {} from "std:3d";` 时也会检查。扩展不可用时在导入处报 `E_BACKEND`。

- `std:3d` 的所有函数固定使用 C++。例如，用 `--backend python --3d-backend python` 编译 Orbit 时，Python 执行 VELA 代码并渲染 `!space3d`，C++ 执行 `icosahedron(2)`。
- `lights`、材质、平面投影阴影、轮廓与隐藏线样式需要将 `--3d-backend` 设为 `auto` 或 `cpp` 并安装三维扩展。显式选择 `python` 时使用这些属性会报 `E_BACKEND`。
- 两个内核共用 VELA 数据对象、源码位置、预算、取消和 SVG 路径解析。网格仍返回可读写的普通数组。传给 `surface` 等函数的回调按原顺序交给 `--backend` 选定的虚拟机执行。
- 增量缓存记录实际使用的三维后端及其构建信息。切换后端时，依赖这些计算的缓存条目会重新求值。

| 阶段 | 工作内容 |
| --- | --- |
| `collect` | 按声明顺序收集图元，计算变换与网格拓扑、面法线、光照与相机轨迹。函数按 `(t,i)` 取样，宏和网格拓扑只收集一次。 |
| `pack` | 每个空间块先批量调用一次 `render_scene`。需要细化遮挡边界时，使用已采集的姿态分批补算，无需再次执行用户代码。每批最多传入 2,048 个相机环绕角度。动态场景另传相机、内参及每组变换的绝对矩阵序列，子图元按索引共享。绑定检查类型、索引、范围和复制上限，把数值与拓扑复制到 C++ 自有缓冲区。 |
| `kernel` | 逐帧从局部顶点应用变换，计算相机姿态、透视或正交投影、裁剪、BVH 遮挡候选、线段与面片可见性、解析椭圆与可见弧、边界连接、简化和坐标格式化。 |
| `unpack` | 将路径、锚点、解析图元属性与帧索引转为输出通道。动画通道还携带原始面编号、线段端点和遮挡来源，供两个后端共用的插值逻辑核对。 |
| `assemble` | 三维内核识别相接构件、插值姿态、计算接收面阴影并细分矢量贴图。Python 协调补采样，核对投影后的 SVG 通道，确定关键帧与切换边界，按声明顺序组装并提交元素。 |

插值检查比较实际补采样的投影与 SVG 线性插值的位置，默认容差为 0.25 个画布单位。`-O2` 的 `--visual-error` 更小时采用较小值。检查只约束测过的位置。独立的同色网格区域可以分别核对，在采样时刻和切换方式相同时合并输出。补采样受计算量上限约束，无法验证的构件区间会同步切换。显式 `keyTimes` 保留原值及同一时刻的先后顺序。

Python 后端复用相同的收集和装配逻辑，`pack`、`unpack` 均为零。五个阶段统计空间块内的耗时。解析源码、空间块外的 VELA 计算以及最终 XML 序列化等也计入端到端耗时。

`Math.sin`、`Math.cos`、三维旋转和环绕相机共用定点角度约简和统一的舍入顺序。C++ 根据每批角度构造各帧的相机和投影。其他超越函数仍可能受平台数学库的末位舍入影响。

每次编译按需创建一个线程池，供各空间和每轮补采样复用。首帧建立可共享的缓存，小批次直接串行执行。其他帧可共享只读网格、邻接表和变换序列，每个线程独立计算顶点、轮廓和可见性。按帧号合并结果与计数。遇到错误、首次需要离散化静态椭圆或局部预算不足时，调用线程按原顺序重算相应帧，保留最早诊断。

投影、裁剪与消隐期间释放 GIL。启用取消回调或步骤观察时串行采样。建模与查询需要访问虚拟机对象，在持有 GIL 时执行。长循环定期短暂获取 GIL 检查 Python 信号和取消回调，单个静态帧内也能取消。取消返回 `E_BUDGET`，回调主动抛出的异常原样传播。步数、累计分配和字符串限制沿用原有计费规则。成功和失败都会回写已消费的计数。逻辑分配预算与进程实际内存峰值分开统计。

几何错误沿用 `E_3D`。原生错误通过来源编号还原场景、相机或图元的位置及宏调用栈，诊断可附带从零开始的帧号 `frame`。如果补采样失败，`frame` 与 `interval_end_frame` 是源码所给区间的左右帧号，`refinement_time` 是周期内归一化的补采样时刻。原生内核不修改文档。所有帧计算并组装成功后才一次提交空间块，失败时不会留下部分节点、引用或完成事件。

## 构建与复测

```sh
python -m pip wheel --no-deps --wheel-dir wheelhouse .
python -m pip wheel --no-deps --wheel-dir wheelhouse ./native
```

将两个 wheel 安装到新虚拟环境，在仓库目录外运行 `python -I -c "import vela, _vela_native3d as n; print(vela.__file__, n.__file__, n.build_info())"` 检查来源。开发环境也可执行 `python -m pip install -e . -e ./native`，修改 C++ 后重新安装扩展。

```sh
python -m unittest tests.test_vm tests.test_vm_arithmetic -v
VELA_TEST_SUITE=full VELA_BACKEND=python VELA_3D_BACKEND=python python -m unittest discover -v
VELA_TEST_SUITE=full VELA_BACKEND=cpp VELA_3D_BACKEND=cpp python -m unittest discover -v
VELA_BACKEND=cpp VELA_3D_BACKEND=cpp python -m tests.render
```

第一条命令用同一份输入对照 Python 和 C++ 的输出、事件、诊断和预算。运行前需安装扩展，否则原生差分用例会跳过。其余命令的环境变量写法适用于 Bash。PowerShell 中可分别设置 `$env:VELA_TEST_SUITE`、`$env:VELA_BACKEND` 和 `$env:VELA_3D_BACKEND`。浏览器对照和可选分词测试所需依赖见[编译器使用说明](usage_CN.md#测试与复现)。

[跨平台 CI](../.github/workflows/native-3d.yml) 分开验证纯 Python 环境与安装后的扩展。原生矩阵包含 Windows x64、Linux x86-64 和 macOS 两种架构，各构建 CPython 3.10、3.12 的 wheel。Linux CI 目标为 manylinux_2_28，macOS 部署目标为 14.0。每个系统和 Python 版本组合独立运行测试，逐字节检查示例 SVG，并比较同机两种后端的输出、动画、步骤事件和预算计数。
