# `std:3d` · 3D modeling

**English** · [简体中文](std-3d_CN.md)

[Primitives](#primitives) · [3D curves](#3d-curves) · [Profiles and surfaces](#profiles-and-surfaces) · [Transforming, joining and texturing geometry](#transforming-joining-and-texturing-geometry) · [Queries and vector operations](#queries-and-vector-operations) · [Native extension](#native-extension)

Use [named imports](spec.md#111-imports-and-exports) from `std:3d` to build meshes, sample curves and query geometry. The module requires the [C++ extension](#installation-and-verification). The [`!space3d` block](spec.md#9-3d-space), basic primitives and [`camera.project`](spec.md#96-compile-time-projection-queries) work without importing the module.

Modeling functions build geometry objects at compile time. Spread an object onto a `mesh` in `!space3d` to draw it. Each use of the same object can have a separate style and transform.

```vela
!vela 0.5;
import {lathe, box} from "std:3d";

const post=lathe([[0,-1],[.32,-1],[.32,-.8],[.2,-.7],[.2,1],[0,1]],16);
svg "0 0 320 200" {
  !space3d eye="3 2 7" light="-2 5 4" {
    for(const x of [-2,0,2]) {
      mesh ...post transform=$(`translate(${x} 0 0)`) fill=#a54532;
    }
    mesh ...(box(5,.3,1)) transform="translate(0 1.15 0)" fill=#dbad68;
  }
}
```

Geometry inputs accept [flat arrays from JavaScript](spec.md#94-mesh-visibility-and-lighting). Returned geometry uses ordinary arrays with nonempty `vertices` (an array of XYZ triples) and `faces` (an array of index arrays). Optional `edges`, `groups` and `uv` record stroke candidates, per-face groups and per-vertex texture coordinates. Spreading the whole object retains these fields. With `uv`, also provide the 2D child block from [section 9.8](spec.md#98-mesh-textures). Input coordinates and vectors are numeric arrays with finite components of absolute value at most `1e24`. Lengths and primitive radii must be positive. Segment counts are integers up to 4096 and at least 3 unless stated otherwise.

## Primitives

These primitives are centered at the origin with faces wound counterclockwise as seen from outside. Values after equals signs are defaults for omitted arguments.

| Function | Geometry |
| --- | --- |
| `box(w=1,h=w,d=w)` | Width, height and depth along X, Y and Z. `box(2)` is a cube with edge length 2. |
| `sphere(r=1,n=24,m=12)` | Radius `r`, `n` segments around Y and `m` segments from south to north pole, with `m≥2`. |
| `cylinder(r=1,h=1,n=24)` | Cylinder along Y with radius `r`, height `h`, `n` segments around the circumference and caps at both ends. |
| `cone(r=1,h=1,n=24)` | Cone with base radius `r`, height `h`, `n` segments around the circumference, a closed base and the tip toward positive Y. |
| `torus(R=1,r=.25,n=36,m=16)` | Ring in the XZ plane with major radius `R` greater than tube radius `r`. Uses `n` segments around the ring and `m` around the tube. |
| `icosahedron(edge=2)` | Regular icosahedron with edge length `edge` |

## 3D curves

`bezier(points)` builds a quadratic or cubic Bézier curve from 3 or 4 XYZ control points. `catmullRom(points,closed=false)` builds a centripetal Catmull–Rom spline through at least two XYZ points. Adjacent points must differ. `closed` is a boolean. A closed curve may repeat its first point at the end and must retain at least three points after removing that repetition.

Curves are immutable, copy their control points at construction and must have positive length. Below, `u` is a fraction of arc length in [0,1]. Numerical integration approximates arc length. On a closed curve, `u=1` and `u=0` give the same point, tangent and frame.

| Method | Return value |
| --- | --- |
| `c.getLength()` | Total curve length |
| `c.getPointAt(u)`, `c.getTangentAt(u)` | XYZ position or unit tangent |
| `c.getFrameAt(u)` | 3D matrix with its local origin on the curve, positive Z along the tangent and X and Y parallel transported along the curve. Closed curves correct twist at the seam. |
| `c.getSpacedPoints(n)` | `n+1` points dividing the curve into n equal arc lengths, including both endpoints. `n` is an integer from 1 to 4096. |

```vela
!vela 0.5;
import {bezier,box} from "std:3d";
const rail=bezier([[-3,-1,0],[0,3,1],[3,-1,0]]);
svg "0 0 320 180" {
  !space3d dur=3s samples=24 light="-1 2 3" {
    polyline $(rail.getSpacedPoints(48)) stroke=#627890;
    mesh ...(box(.4,.4,.8)) transform=$(t=>rail.getFrameAt(t)) fill=#df8732;
  }
}
```

## Profiles and surfaces

- `extrude(profile,depth)` extrudes from `z=0` to `z=depth`, generating two caps and side faces. `profile` accepts one or more lists of `[x,y]` points. Each ring needs at least three distinct points and uses Y up. Rings close automatically and may repeat their first point at the end. An SVG path string or `Path2D` also works if every subpath closes with `Z` or `z`. Path conversion negates Y and samples each Bézier segment or nondegenerate arc into 16 line segments at equal parameter intervals. Concave profiles are allowed. Multiple rings form holes by the even-odd rule. Contours cannot cross themselves or each other, touch tangentially or double back and overlap.
- `lathe(profile,n=32)` revolves a polyline of at least two `[r,y]` points once around Y. Each ring starts at `[r,y,0]` and samples toward positive Z. Radius `r` is nonnegative. Adjacent points must differ and cannot both lie on the axis. A zero-radius endpoint closes on the axis. Other ends stay open. Repeating the first point at the end closes the profile, which then needs at least three distinct points.
- `loft(rings)` connects corresponding vertices of at least two successive XYZ rings without caps. Each ring must have the same number of points, at least 3, with corresponding starting points and winding. Each ring closes automatically. Do not repeat its first point.
- `sweep(radius,path,n=16)` sweeps a circular tube of radius `radius` along an XYZ polyline with `n` segments around the circumference. `sweep(profile,path)` uses an automatically closed 2D profile with at least three points and nonzero area. The section is perpendicular to the path tangent and oriented by parallel transport. The path needs at least two points, with no coincident neighbors or immediate reversals. Open paths have no caps. Repeating the first point at the end closes the path and requires at least three distinct points. Both forms accept a curve object for `path`, equivalent to passing `path.getSpacedPoints(64)`.
- `surface(fn,nu,nv,options={})` samples the unit square. For each row `v=j/nv` it visits `u=i/nu` from left to right, calls `fn(u,v)` and copies the returned `[x,y,z]`. The cross product of the u and v directions defines the front. By default, each direction needs at least one segment and includes parameters 0 and 1. Boolean options `closedU` and `closedV` default to `false`. A closed direction requires at least 3 segments, skips parameter 1 and connects the last column or row to the first.

`loft`, `sweep` and `surface` split nonplanar or concave quads when generating meshes. Internal diagonals receive no stroke. Avoid coincident adjacent samples and degenerate cells.

## Transforming, joining and texturing geometry

The functions below return independent geometry objects. They preserve input face order and leave the original arrays unchanged.

- `transform(geometry,matrix)` applies a 3D affine matrix object or a column-major 16-element array from [section 9.3](spec.md#93-geometry-transforms-and-styles) to the vertices. Indices, `edges`, `groups` and `uv` stay unchanged. Reflection reverses face orientation.
- `join(geometries)` concatenates a nonempty array in order. It offsets vertex indices by the total vertex count of preceding inputs without welding coincident points. Groups receive consecutive numbers starting at 0 in order of first appearance within each input. Inputs never share group numbers. Each ungrouped input gets one group. If any input specifies `edges`, others receive their default edge sets. Either all inputs must supply `uv` or all must omit it.
- `uv(geometry,mode="auto")` generates or replaces per-vertex `[u,v]` pairs. `"box"` uses planar projection along each face's dominant normal axis. `"cylinder"` and `"sphere"` use cylindrical and spherical mappings around Y. `"auto"` recognizes uniformly segmented surfaces of revolution around Y, including spheres and tori, and uses `"box"` elsewhere. It duplicates vertices at seams and poles as needed, remapping face and stroke indices while preserving each original edge's stroke selection. Degenerate mappings fall back to planar projection. A second degeneracy is an error. Use the result directly, as in `mesh ...(uv(box(2))) { circle .5 .5 .3 fill=red; }`.

## Queries and vector operations

| Function | Return value |
| --- | --- |
| `bounds(geometry)` | Local axis-aligned bounding box `{min,max,center,size}` of the nonempty XYZ list in `geometry.vertices`. Each field is a three-component array. |
| `faceNormal(geometry,faceIndex)` | Unit normal from vertex winding for the face at the given zero-based index |
| `raycast(geometry,origin,direction)` | Nearest double-sided hit from `origin` along nonzero `direction`, as `{point,distance,normal,faceIndex}`, or `null` on a miss |
| `dot(a,b)` | Dot product of two three-component vectors |
| `cross(a,b)` | Right-handed cross product |
| `normalize(v)` | Unit vector in the direction of the three-component vector `v`. A zero vector is an error. |
| `project(view,point)` | Projection of world `point` through an explicit camera, with the same return format and clipping rules as `camera.project` in [section 9.6](spec.md#96-compile-time-projection-queries) |

Face queries use the geometry's own coordinate system. Queried faces must be planar convex polygons. Ray directions are normalized automatically and `distance` is actual distance. Hits on a boundary or at the ray origin count. Parallel faces are skipped. Equal distances favor the earlier face. The `normal` follows face winding.

`project` works independently in 2D SVG without reading or changing the current 3D camera. `view` is a plain object accepting three-component arrays for `eye`, `target` and `up` along with `near`, `far`, `mode`, `fx`, `fy`, `cx` and `cy`. See [section 9.2](spec.md#92-coordinates-extrinsics-and-intrinsics) for meanings and defaults. Specify the viewport with a `viewBox` array or string, or omit it to use the root canvas. Outside a canvas, provide `viewBox` or all four `fx fy cx cy` fields. With only complete intrinsics and no canvas, clipping checks just the near and far planes.

```vela
!vela 0.5;
import {project} from "std:3d";

svg "0 0 240 160" {
  const view={eye:[3,2,7],fx:180,fy:180};
  for(const point of [[0,0,0],[0,1,0],[0,2,0]]) {
    const p=project(view,point);
    if(p && p[5]) {
      circle $(p[0]) $(p[1]) $(.1*p[2]) fill=#168197;
    }
  }
}
```

## Native extension

`vela-svg-native` provides a compile-time virtual machine (VM), a 3D kernel and optional [audio kernels](usage.md#media-export). The VM and 3D backend can be selected independently.

### Installation and verification

The main package requires only Python 3.10 or later. Run these commands from the repository root in one virtual environment.

```sh
python -m pip install .
python -m pip install ./native
python -m vela build examples/orbit.vela --backend cpp --3d-backend cpp -o orbit.svg --manifest orbit.json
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

### Selecting backends

| Stage | CLI flag | Python argument | Environment variable | Default |
| --- | --- | --- | --- | --- |
| Compile-time computation | `--backend` | `backend` | `VELA_BACKEND` | `python` |
| `!space3d` and `camera.project` | `--3d-backend` | `backend3d` | `VELA_3D_BACKEND` | `auto` |

`check`, `build` and `export` accept both flags. Explicit values take precedence over environment variables. `python` selects the reference implementation, `cpp` requires the native module, and `auto` falls back to Python only if the module is absent.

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

### Compile-time computation

Both backends start with the same Python syntax tree. The reference interpreter runs it directly. The C++ VM compiles blocks and expressions on demand and caches them for one compilation. Expressions use stack instructions with source offsets. Branches and optional chains jump over unselected operations, so short-circuiting skips their random draws and assignments.

The VM handles arithmetic, control flow and calls to functions and macros. It shares Python objects, destructuring helpers, the standard library, the random generator, node commits and XML serialization with the reference interpreter. Standard library callbacks return to the current VM. The VM holds the GIL during computation and releases it for 3D sampling.

Numeric plans split fixed-length arrays into scalar registers. Consecutive `dot`, `cross`, `normalize` and arithmetic operations can run as one C++ block. The VM executes and meters the first call. If input types, lengths, numeric ranges or remaining budgets fail a guard, execution resumes at the original call site. The C++ VM can also accelerate individual vector calls in functions that mix numbers with strings or other operations.

Blocks and nested XML use explicit stacks. Recursive calls remain subject to `--max-depth` and the host thread’s available stack. Very deep expressions and recursion may hit host limits at different points on each backend. Both report `E_BUDGET`.

### 3D execution and diagnostics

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

### Building and testing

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
