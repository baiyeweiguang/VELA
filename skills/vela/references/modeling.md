# VELA · Modeling with `std:3d`

## Mesh builders

Named imports from `"std:3d"` return geometry for [3D](space3d.md). `mesh ...shape` keeps `vertices`, `faces` and optional `edges` suppressing triangulation diagonals. Manual edges join neighboring face indices. Styles and transforms are per instance.

### Centered solids · Y up

```text
box(w=1,h=w,d=w)          icosahedron(edge=2)
cylinder(r=1,h=1,n=24)    cone(r=1,h=1,n=24)
sphere(r=1,n=24,m=12)     torus(R=1,r=.25,n=36,m=16)
```

Positive lengths, R > r. Integer segments ≤ 4096, n ≥ 3 around Y. Sphere m ≥ 2 pole to pole, torus m ≥ 3 around tube.

### Profiles and grids

| Signature | Geometry |
|---|---|
| `extrude(profile,depth)` | Z=0 to depth. XY ring or rings (Y up), SVG path string or Path2D (Y flipped, close with Z). Even-odd holes. Rings cannot touch or cross |
| `lathe(profile,n=32)` | Revolve `[[radius,y],...]` around Y. Zero radius caps an end |
| `loft(rings)` | Connect XYZ rings of equal size ≥ 3. Match start and winding. Omit repeated endpoints |
| `sweep(radius,path,n=16)`, `sweep(xyRing,path)` | Follow XYZ polyline or curve. Repeat first polyline point to close. Loft and sweep leave open ends uncapped |
| `surface(fn,nu,nv,options)` | Sample `(u,v)=>[x,y,z]` on [0,1]². Optional `{closedU:true}` or `{closedV:true}` wraps that axis, omitting its last sample. ≥ 3 segments wrapped, ≥ 1 otherwise. No coincident neighbors |

## Curves

```vela
vela! 0.9;
import * as d3 from "std:3d";
import {bezier,sweep} from "std:3d";
const arc=bezier([[-2,0,0],[0,3,0],[2,0,0]]);
svg! "0 0 160 100" {
  emit! $(d3.scene({},[d3.mesh(sweep(.15,arc.getSpacedPoints(12)),{fill:"#168197"})]));
}
```

`bezier(points)` takes 3 or 4 XYZ controls. `catmullRom(points,closed=false)` interpolates ≥ 2 points (≥ 3 closed), adjacent points distinct.

`getLength()` gives total length. `getSpacedPoints(n)` divides it into n intervals. `getPointAt(t)`, `getTangentAt(t)` and `getFrameAt(t)` use arc fraction t in [0,1]. `transform=$(t=>arc.getFrameAt(t))` aligns +Z to the tangent.

## Vector math and projection

`dot(a,b) cross(a,b) normalize(v)` use XYZ arrays, v nonzero.

`project(view,point)` takes an explicit camera. Same camera fields and nullable result as [3D projection](space3d.md#motion-and-projection). Outside SVG add `viewBox` or all four intrinsics.

## Example · Reusable posts

```vela
vela! 0.9;
import * as d3 from "std:3d";
import {box,lathe} from "std:3d";
const post=lathe([[0,-1],[.4,-1],[.2,-.7],[.2,1],[0,1]],16);
svg! "0 0 320 200" {
  d3.scene! camera=$({eye:[3,2,7],light:[-2,5,4]}) {
    for(const x of [-2,0,2]) {
      d3.mesh! $post $({transform:`translate(${x} 0 0)`,fill:"#a54532"});
    }
    d3.mesh! $(box(5,.3,1)) $({transform:"translate(0 1.15 0)",fill:"#dbad68"});
  }
}
```
