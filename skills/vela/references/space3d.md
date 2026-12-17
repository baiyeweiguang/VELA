# VELA · 3D

Place `!space3d` at the root SVG child level, optionally inside a timeline. Put objects that must occlude each other in the same block. Separate blocks draw in document order. Spaces cannot nest.

The basic syntax below works with pure Python. Read additional references only for the features you need.

| Task | Read |
| --- | --- |
| Pass typed mesh arrays from Node.js or Three.js | [Interop](interop.md#typed-arrays) |
| Generate meshes, combine solids, follow 3D curves, query surfaces or generate UVs with `std:3d` | [Modeling](modeling.md) |
| Use multiple lights, materials, shadows, contours or hidden line styles | [Shading and line drawing](shading.md) |
| Attach SVG artwork to a plane or mesh, or clip an overlay to visible faces | [Surfaces and clips](surfaces.md) |

```vela
!vela 0.5;
const V=[[-2,-1,0],[2,-1,0],[0,2,0],[0,0,2]];
const F=[[0,1,3],[1,2,3],[2,0,3],[0,2,1]];
svg "0 0 240 180" {
  !space3d eye="4 3 8" light="1 2 3" ambient=.3 orbit=360 dur=6s samples=36 {
    mesh $V $F fill=#168197 stroke=#13465c;
  }
}
```

Coordinates are unitless, right-handed, Y up. Set camera (eye, target, up, near, far), lens (mode, fx, fy, cx, cy), light (light, ambient) and orbit (orbit in degrees, dur, samples or keyTimes, repeatCount) on the block. Timing alone gives zero rotation. Spread shared options with `!space3d ...view { ... }`. Each group can also use a directive before geometry. Never configure the same group twice.

- Optional `!camera ex ey ez tx ty tz;` defaults to eye (0,0,10) looking at the origin. Keep the eye distinct from the target and the up vector off the view axis.
- Optional `!intrinsic fx fy cx cy;` defaults to centered perspective with 60° vertical field of view. Insert `ortho` before the fields for orthographic projection. Later blocks inherit camera and intrinsics. Use `!camera;` and `!intrinsic;` to reset.
- `!light` takes a nonzero direction toward the light and shades hex fills by face winding. `!orbit` rotates the camera around the target in degrees. Both are local to one block.

Use these 3D fields, supplying all geometry values.

```text
line x1 y1 z1 x2 y2 z2
point/text x y z
rect/plane x y z width height
circle cx cy cz r
ellipse cx cy cz rx ry
polyline/polygon points
mesh vertices faces
```

Use XYZ triples and faces of at least three distinct zero-based indices. Do not repeat the first index. Triangulate concave or nonplanar faces. Choose `mode=solid` for filled faces, `mode=hidden` for visible edges only, or `mode=wireframe` for edges without occluding faces. Occluders are opaque. Group related parts in a 3D `g` with a shared `transform` such as `"translate(1 0 0) rotateY(30)"`.

For motion use `!orbit` or an outer `!timeline`. Sample a transform, camera eye/target, intrinsics or light direction with `(t,i)`. For instance, `!camera eye=$(t=>[2*t,1,8]);` moves the eye along X. Keep mesh topology fixed.

For a 2D label, `camera.project([x,y,z],degrees)` projects world coordinates into the root SVG. The optional angle is relative to the current camera. The result is `[u,v,sx,depth,sy,inView]` or `null` outside the depth range. Check for null before destructuring. `inView` tests the frustum only. For a local point use `camera.project(getCTM()*[x,y,z])`.
