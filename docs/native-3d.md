# Accelerating VELA compilation

**English** · [简体中文](native-3d_CN.md)

`vela-svg-native` provides a compile-time virtual machine (VM), a 3D kernel and optional [audio kernels](usage.md#media-export). The VM and 3D backend can be selected independently. Importing `std:3d` requires the C++ 3D kernel. Basic 3D primitives and `camera.project` work in pure Python.

## Installation and verification

The main package requires only Python 3.10 or later. Run these commands from the repository root in one virtual environment.

```sh
python -m pip install .
python -m pip install ./native
python -m vela compile examples/orbit.vela --backend cpp --3d-backend cpp -o orbit.svg --manifest orbit.json
```

The second command builds the extensions from source. This revision uses `vela-svg-native` 0.5.0, 3D API version 7 and VM API version 2. Reinstall `./native` in the same environment after upgrading. To use a prebuilt wheel, replace `./native` with the path to a `.whl` matching the OS, CPU architecture and CPython minor version. Installing a wheel requires no compiler, NumPy, GPU or display server. The compiler and native extensions ship separately. The extension version is independent of the language version.

Building from source requires Python development headers, CMake 3.18 or later and a compiler and standard library with C++20 support. An isolated pip build installs scikit-build-core and pybind11, plus CMake and Ninja as needed.

| Platform | Building from source |
| --- | --- |
| Windows x64 | Use the Desktop development with C++ workload in Visual Studio 2022 Build Tools, including MSVC v143 and the Windows SDK. Run the commands in the x64 Native Tools Command Prompt. |
| Linux x86-64 | Use GCC 14 or Clang with equivalent C++20 library support. On Debian, install `build-essential` and the Python development package for your interpreter. |
| macOS Apple Silicon / Intel | Install recent Xcode Command Line Tools. Match the Python architecture to the build target. |

In the resulting `orbit.json`, check that `vm.used`, `backend3d.used` and `backend3d.stdlib` are all `cpp`. They identify the VM, the basic 3D renderer and the modeling library, respectively.

With the C++ VM, `vm.version` reports the loaded extension version. `vm.capabilities.numeric_call` indicates whether regular calls can enter the numeric engine. `vm.capabilities.sincos` reports native sine and cosine support. For actual use, see [Numeric optimization](usage.md#numeric-optimization).

## Selecting backends

| Stage | CLI flag | Python argument | Environment variable | Default |
| --- | --- | --- | --- | --- |
| Compile-time computation | `--backend` | `backend` | `VELA_BACKEND` | `python` |
| `!space3d` and `camera.project` | `--3d-backend` | `backend3d` | `VELA_3D_BACKEND` | `auto` |

`compile`, `export`, `build`, `check`, `steps`, `render` and `diff` accept both flags. Explicit values take precedence over environment variables. `python` selects the reference implementation, `cpp` requires the native module, and `auto` falls back to Python only if the module is absent.

Both `auto` and `cpp` report missing shared libraries, API mismatches and initialization failures in installed extensions. Native execution errors are final. For loading problems, check the installation path with `python -m pip show vela-svg-native` and reinstall a compatible build with the same interpreter.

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

The manifest records the requested and selected basic 3D backends in `backend3d.requested` and `backend3d.used`. Until selection, `used` is `null`. Importing `std:3d` sets `backend3d.stdlib` to `cpp`. See `build_info` and `counters` for build details and statistics.

`counters` records scenes, original `frames`, any extra `refinement_frames` used to resolve occlusion, and sampling costs in steps and logical bytes allocated. `model_calls` counts calls to `std:3d` and `camera.project`, including calls replayed by an incremental build. A full revolution reuses the first frame at the final time, counting it once. `profile3d=True` adds stage timings in seconds and `backend3d.parallel_frames`, the total original and refinement frames actually processed in parallel.

For repeated meshes within a space, C++ compares face index sequences and logical edges. Matches share topology. Equal vertices and matrices also allow reuse of transformed vertices. Each draw still computes its own material and visibility. The cache holds the 16 most recently added topologies and compares nested arrays by content to detect mutations. A cancellation callback disables this cache.

`counters.topology_hits` counts reused topologies. `vertex_hits` counts the subset that also reused vertices. Hits consume the same logical budget in the original order. Outline selection shares mesh adjacency and static normals within a batch. Camera changes trigger silhouette updates and primitive transforms update the affected normals.

## Compile-time computation

Both backends start with the same Python syntax tree. The reference interpreter runs it directly. The C++ VM compiles blocks and expressions on demand and caches them for one compilation. Expressions use stack instructions with source offsets. Branches and optional chains jump over unselected operations, so short-circuiting skips their random draws and assignments.

The VM handles arithmetic, control flow and calls to functions and macros. It shares Python objects, destructuring helpers, the standard library, the random generator, node commits and XML serialization with the reference interpreter. Standard library callbacks return to the current VM. The VM holds the GIL during computation and releases it for 3D sampling.

Numeric plans split fixed-length arrays into scalar registers. Consecutive `dot`, `cross`, `normalize` and arithmetic operations can run as one C++ block. The VM executes and meters the first call. If input types, lengths, numeric ranges or remaining budgets fail a guard, execution resumes at the original call site. The C++ VM can also accelerate individual vector calls in functions that mix numbers with strings or other operations.

Blocks and nested XML use explicit stacks. Recursive calls remain subject to `--max-depth` and the host thread’s available stack. Very deep expressions and recursion may hit host limits at different points on each backend. Both report `E_BUDGET`.

## 3D execution and diagnostics

The linker loads the 3D extension as soon as the entry file or a dependency imports `std:3d`. Unused functions and empty imports such as `import {} from "std:3d";` also trigger the check. Missing support raises `E_BACKEND` at the import.

- All `std:3d` functions use C++. For example, with `--backend python --3d-backend python`, Python runs the Orbit program and renders `!space3d` while C++ computes `icosahedron(2)`.
- `lights`, materials, planar shadows, outlines and hidden-line styles require the 3D extension and `--3d-backend auto` or `cpp`. Selecting `python` explicitly raises `E_BACKEND` for these attributes.
- Both kernels share VELA data objects, source positions, budgets, cancellation and SVG path parsing. Meshes return ordinary mutable arrays. Callbacks to functions such as `surface` run in order on the VM selected by `--backend`.
- The incremental cache records the actual 3D backend and its build information. Switching backends invalidates dependent entries.

| Stage | Work |
| --- | --- |
| `collect` | Collect primitives in declaration order. Evaluate transforms, mesh topology, face normals, lighting and camera paths. Sample functions with `(t,i)`. Collect macros and topology once. |
| `pack` | Each space first makes one batched `render_scene` call. Refinement batches reuse collected poses without rerunning user code. Each batch accepts up to 2,048 orbit angles. Dynamic scenes also provide camera and lens sequences and absolute matrices for each transform group, shared by index among children. The binding validates types, indices, ranges and copy limits, then copies numbers and topology to C++ buffers. |
| `kernel` | For each frame, transform local vertices, compute camera pose and perspective or orthographic projection, clip geometry, query the BVH for occluders, determine segment and face visibility, solve ellipses and visible arcs analytically, join boundaries, simplify and format coordinates. |
| `unpack` | Convert paths, anchors, analytic primitive attributes and frame indices to output channels. Animation channels retain original face IDs, segment endpoints and occlusion sources for the interpolation checks shared by both backends. |
| `assemble` | The 3D kernel identifies connected components, interpolates poses, computes shadows on receivers and subdivides vector textures. Python coordinates refinement, checks projected SVG channels, chooses keyframes and switching boundaries, and assembles and commits elements in declaration order. |

Interpolation checks compare a refined projection to SVG linear interpolation. The default tolerance is 0.25 canvas units. A smaller `--visual-error` at `-O2` takes precedence. The check covers only positions actually tested. Independent mesh regions of the same color can be checked separately and combined when their sample times and switching modes match. Refinement has a work limit. Unverified component intervals switch in sync. Explicit `keyTimes` keep their original values and ordering at equal times.

The Python backend shares collection and assembly, with zero time for `pack` and `unpack`. The five stages measure time inside each space. End-to-end time also includes parsing, VELA computations outside spaces and final XML serialization.

`Math.sin`, `Math.cos`, 3D rotations and camera orbits share fixed-point angle reduction and rounding order. C++ constructs frame cameras and projections from each batch of angles. Platform math libraries may still affect the last bit of other transcendental functions.

Each compilation creates a thread pool on demand and shares it across spaces and refinement passes. The first frame initializes shared caches. Small batches run serially. Other frames share read-only meshes, adjacency and transform sequences. Each worker computes its own vertices, outlines and visibility. Results and counters merge in frame order. On errors, first-time tessellation of a static ellipse or insufficient local budget, the calling thread replays affected frames in order to preserve the earliest diagnostic.

Projection, clipping and visibility run without the GIL. Cancellation callbacks and step observers select serial sampling. Modeling and queries access VM objects and hold the GIL. Long loops briefly acquire it to poll Python signals and cancellation even within a single static frame. Cancellation reports `E_BUDGET`. Exceptions raised by callbacks propagate unchanged. Step, allocation and string charges follow the usual rules. Success and failure both publish the counters consumed. Logical allocation and peak process memory are separate metrics.

Geometry errors use `E_3D`. Native errors map source IDs back to scenes, cameras, primitives and macro stacks. Diagnostics may include the zero-based `frame`. On a refinement failure, `frame` and `interval_end_frame` identify the source interval endpoints and `refinement_time` gives the normalized sample time within the cycle. The native kernel leaves the document untouched. A space commits only after all frames have been computed and assembled, so a failure leaves no partial nodes, references or completion events.

## Building and testing

```sh
python -m pip wheel --no-deps --wheel-dir wheelhouse .
python -m pip wheel --no-deps --wheel-dir wheelhouse ./native
```

Install both wheels in a fresh environment. From outside the repository, check their locations with `python -I -c "import vela, _vela_native3d as n; print(vela.__file__, n.__file__, n.build_info())"`. For development use `python -m pip install -e . -e ./native` and reinstall the extension after editing C++.

```sh
python -m unittest tests.test_vm tests.test_vm_arithmetic -v
VELA_TEST_SUITE=full VELA_BACKEND=python VELA_3D_BACKEND=python python -m unittest discover -v
VELA_TEST_SUITE=full VELA_BACKEND=cpp VELA_3D_BACKEND=cpp python -m unittest discover -v
VELA_BACKEND=cpp VELA_3D_BACKEND=cpp python -m tests.render
```

The first command compares outputs, events, diagnostics and budgets on the same inputs. Install the extensions or the native comparisons will be skipped. The other commands use Bash syntax. In PowerShell set `$env:VELA_TEST_SUITE`, `$env:VELA_BACKEND` and `$env:VELA_3D_BACKEND` separately. See the [compiler manual](usage.md#testing-and-reproduction) for browser and tokenizer dependencies.

[Cross-platform CI](../.github/workflows/native-3d.yml) runs full discovery in a pure Python environment and against installed wheels. The native matrix builds CPython 3.10 and 3.12 wheels for Windows x64, Linux x86-64 and both Mac architectures. Linux targets manylinux_2_28 and macOS targets 14.0. Each combination checks example SVGs byte for byte and compares output, animation, step events and budget counts across backends on the same machine.
