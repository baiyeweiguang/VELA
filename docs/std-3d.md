# `std:3d` · 3D modeling

**English** · [简体中文](std-3d_CN.md)

[Primitives](#primitives) · [3D curves](#3d-curves) · [Profiles and surfaces](#profiles-and-surfaces) · [Projection and vector operations](#projection-and-vector-operations) · [Rendering](#rendering)

Use [named imports](spec.md#111-imports-and-exports) from `std:3d` to build meshes, sample curves and project points. The [`!space3d` block](spec.md#9-3d-space), basic primitives and [`camera.project`](spec.md#96-compile-time-projection-queries) work without importing the module.

Modeling functions build geometry objects at compile time. Spread an object onto a `mesh` in `!space3d` to draw it. Each use of the same object can have a separate style and transform.

```vela
!vela 0.7;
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

Builders return ordinary arrays of XYZ triples (`vertices`) and lists of vertex indices (`faces`). Spread the whole object to preserve `edges` and keep internal triangulation diagonals out of strokes. For [external geometry](interop.md#meshes-and-pcm), supply per-face `groups` and [texture coordinates](spec.md#98-mesh-textures) `uv` on the `mesh` as needed. Input coordinates and vectors are numeric arrays with finite components of absolute value at most `1e24`. Lengths and primitive radii must be positive. Segment counts are integers up to 4096 and at least 3 unless stated otherwise.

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
!vela 0.7;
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

## Projection and vector operations

| Function | Return value |
| --- | --- |
| `dot(a,b)` | Dot product of two three-component vectors |
| `cross(a,b)` | Right-handed cross product |
| `normalize(v)` | Unit vector in the direction of the three-component vector `v`. A zero vector is an error. |
| `project(view,point)` | Projection of world `point` through an explicit camera, with the same return format and clipping rules as `camera.project` in [section 9.6](spec.md#96-compile-time-projection-queries) |

`project` works independently in 2D SVG without reading or changing the current 3D camera. `view` is a plain object accepting three-component arrays for `eye`, `target` and `up` along with `near`, `far`, `mode`, `fx`, `fy`, `cx` and `cy`. See [section 9.2](spec.md#92-coordinates-extrinsics-and-intrinsics) for meanings and defaults. Specify the viewport with a `viewBox` array or string, or omit it to use the root canvas. Outside a canvas, provide `viewBox` or all four `fx fy cx cy` fields. With only complete intrinsics and no canvas, clipping checks just the near and far planes.

```vela
!vela 0.7;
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

## Rendering

The compiler projects `!space3d` into ordinary SVG. Geometry from `std:3d` and hand-written meshes share the same camera, lighting and visibility rules. Put objects that occlude one another in the same space. The SVG needs no 3D runtime.

Within a mesh, the renderer groups visible face fragments by fill. Opposite edges cancel along shared boundaries, including where one edge meets several shorter edges. Two coplanar triangles with the same fill can therefore produce one outline without a seam. Strokes are separate. Use `contours="silhouette crease"` to omit flat interior edges or specify `edges` for explicit lines. See [mesh visibility and lighting](spec.md#94-mesh-visibility-and-lighting).

Repeated instances can share mesh topology and transformed vertices. Each instance keeps its own material and visibility. Animation frames may run in parallel. The compiler combines results and charges budgets in frame order. Use `--jobs 1` for serial sampling.

```sh
vela build examples/orbit.vela -O1 --projection-digits 3 -o orbit.svg
```

`--projection-digits` controls output precision. Geometry and depth tests retain full precision. For brief occlusions and camera motion, see [Inspecting 3D animation](usage.md#inspecting-3d-animation).
