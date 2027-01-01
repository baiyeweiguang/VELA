# VELA · 3D

Import `std:3d` to build ordinary geometry records. Submit records in paint order to a scene. Put objects that occlude each other into the same scene. Use a separate projection for an inset.

```vela
vela! 0.9;
import * as d3 from "std:3d";
duration! 6s;
const vertices=[[-2,-1,0],[2,-1,0],[0,2,0],[0,0,2]];
const faces=[[0,1,3],[1,2,3],[2,0,3],[0,2,1]];
svg! "0 0 240 180" {
  const view={eye:[4,3,8],light:[1,2,3],ambient:.3,orbit:60*time};
  d3.scene! camera=$view {
    d3.mesh! $({vertices,faces,fill:"#168197",stroke:"#13465c"});
  }
}
```

## Configuration

| Camera fields | Example | Meaning |
|---|---|---|
| eye target up near far | `eye:[0,0,10]` | Distinct eye and target, up off view axis |
| mode fx fy cx cy | `mode:"ortho",fx:20,fy:20` | Scale and principal point. Default perspective, centered, 60° vertical field of view |
| light ambient or lights | `light:[1,2,3]` | Nonzero direction toward source. Hex fills shaded by winding |
| orbit | `orbit:90*time` | Angle in degrees |

Pass the view explicitly at each call. Derive a new one with `{...view,cx:96}`.

## Geometry

Use right-handed XYZ, Y up. Mesh vertices are triples, faces use at least three distinct zero-based indices. Triangulate concave or nonplanar faces. `solid` fills opaque faces, `hidden` draws visible edges and `wireframe` draws all edges. For shared transforms, see [Planetary Drive](../../../examples/3d/planetary-drive.vela).

## Motion and projection

`d3.project(view,point)` returns `[u,v,sx,depth,sy,inView]` or null outside the depth range. Visibility here tests the frustum only. Move the eye explicitly to animate queries.

```vela
vela! 0.9;
import * as d3 from "std:3d";
svg! "0 0 120 80" {
  const view={eye:[0,0,10],fx:100,fy:100};
  const p=d3.project(view,[1,0,0]);
  if(p?.[5]) { circle! $p[0] $p[1] 3; }
}
```

## Related pages

- [Modeling](modeling.md) · solids, profiles, curves, projection
- [Shading](shading.md) · lights, materials, shadows, contours
- [Surfaces](surfaces.md) · artwork, UV mapping, clips
