# VELA · Modeling with `std:3d`

Import only the functions you use, immediately after the version header. `std:3d` requires the VELA C++ extension at link time, even for unused imports and `import {} from "std:3d";`. It works with `--no-imports` and `--3d-backend python`. Without it, use [manual meshes](space3d.md) and `camera.project`. Construct geometry during compilation, then spread it into `mesh` inside `!space3d`. Put style and transform on each instance.

```vela
!vela 0.5;
import {box,lathe} from "std:3d";
const post=lathe([[0,-1],[.4,-1],[.2,-.7],[.2,1],[0,1]],16);
svg "0 0 320 200" {
  !space3d eye="3 2 7" light="-2 5 4" {
    for(const x of [-2,0,2]) {
      mesh ...post transform=$(`translate(${x} 0 0)`) fill=#a54532;
    }
    mesh ...(box(5,.3,1)) transform="translate(0 1.15 0)" fill=#dbad68;
  }
}
```

## Choose a shape

Builders return `{vertices,faces}` with optional `edges`. Spread the whole object to keep triangulation diagonals out of strokes. Manual `edges` are pairs of neighboring indices on faces. Lengths are positive. Use integer segment counts up to 4096 and modest grids for animation.

- Centered solids, Y up. `box(w=1,h=w,d=w)`, `sphere(r=1,n=24,m=12)`, `cylinder(r=1,h=1,n=24)`, `cone(r=1,h=1,n=24)`, `torus(R=1,r=.25,n=36,m=16)`, `icosahedron(edge=2)`. Use `R>r`. `n≥3` around Y. Sphere `m≥2` pole to pole, torus `m≥3` around the tube.
- `extrude(profile,depth)` fills from Z=0 to depth. Use an XY ring or array of rings (Y up), or an SVG path string or Path2D (Y flipped, close each subpath with Z). Nested rings give holes by even-odd fill. Avoid crossings and touching.
- `lathe([[radius,y],...],n=32)` revolves around Y. Use radius zero at an end to cap it.
- `loft(rings)` connects consecutive XYZ rings with equal point counts ≥3. Match starting points and winding. Omit repeated endpoints.
- `sweep(radius,path,n=16)` or `sweep(xyRing,path)` follows an XYZ polyline. Repeat the first path point to close. Loft and sweep leave open ends uncapped.
- `surface((u,v)=>[x,y,z],nu,nv)` samples [0,1]². A fourth argument like `{closedU:true}` or `{closedV:true}` wraps that axis, omitting its last sample. Use ≥3 segments per wrapped axis, ≥1 otherwise. Avoid coincident adjacent points.

## Compute without drawing

Use `dot(a,b)`, `cross(a,b)`, `normalize(v)` on XYZ arrays. Never normalize zero. `bounds(shape)` returns local `{min,max,center,size}` vectors.

`project(view,point)` uses an explicit camera, independent of `!space3d`. Set any of `eye,target,up,near,far,mode,fx,fy,cx,cy,viewBox`. Outside SVG supply a viewBox or all four intrinsics. As with `camera.project`, check for null before reading `[u,v,sx,depth,sy,inView]`. A point in view can still be occluded.

## Curves, composition and surface queries

- `bezier(points)` takes three or four XYZ control points. `catmullRom(points, closed=false)` passes through its points. Supply at least two distinct neighboring points, three for a loop. Both curves work as the second argument of `sweep`. For a lighter mesh pass `curve.getSpacedPoints(12)` to sweep for 12 segments.
- `curve.getLength()` is total length. Use an arc length fraction in [0,1] for `getPointAt(t)`, `getTangentAt(t)` or `getFrameAt(t)`. The frame is a transform matrix with local +Z along the tangent. Use `transform=$(t=>curve.getFrameAt(t))` with a timeline.
- `transform(mesh,matrix)` returns a transformed copy. `join([a,b])` concatenates meshes with distinct groups. Combine all textured or all untextured inputs. For repeated objects just reuse the same mesh with different transforms.
- `faceNormal(mesh,i)` returns a unit vector. `raycast(mesh,origin,direction)` returns the nearest forward hit `{point,normal,distance,faceIndex}` or `null`, in the coordinates of that mesh.
- `uv(mesh)` returns a copy with texture coordinates. Map before moving the mesh. Use `mesh ...(uv(box())) { … }` with SVG content in a unit square. Optional mapping modes are `"box"`, `"cylinder"`, `"sphere"`. Rotation axis is Y.
