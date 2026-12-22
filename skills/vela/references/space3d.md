# VELA · 3D

## Syntax

```text
!space3d [<fields>] { <configuration> <geometry> }
```

Root SVG child, optionally in a timeline. One space shares occlusion. Separate spaces paint in order without nesting. Unitless right-handed XYZ, Y up.

## Configuration

Set each group once via fields, `!space3d ...view { … }` or directives before geometry.

| Block fields | Directive example | Meaning |
|---|---|---|
| `eye target up near far` | `!camera 0 0 10 0 0 0;` | Default view. Distinct eye and target, up off view axis |
| `mode fx fy cx cy` | `!intrinsic ortho 20 20 100 90;` | Scale and principal point. Omit `ortho` for perspective. Default centered, 60° vertical field of view |
| `light ambient` or `lights` | `!light 1 2 3;` | Nonzero direction toward source. Hex fills shaded by winding |
| `orbit dur samples keyTimes repeatCount` | `!orbit angle=360 dur=6s;` | Degrees around target. Timing fields alone imply 0°. Standalone `!orbit` defaults to 360° every 8 s |

Later blocks inherit camera and intrinsics. `!camera;` and `!intrinsic;` reset them. Light and orbit are local.

## Positional fields

```text
line x1 y1 z1 x2 y2 z2
point/text x y z
rect/plane x y z width height
circle cx cy cz r
ellipse cx cy cz rx ry
polyline/polygon points
mesh vertices faces
```

Supply all geometry fields. XYZ points, ≥ 3 distinct zero-based indices per face, no repeated endpoint. Triangulate concave or nonplanar faces.

```text
g transform="translate(1 0 0) rotateY(30)" { mesh $V $F mode=hidden; }
```

`solid` fills opaque faces, `hidden` draws visible edges, `wireframe` draws all edges.

## Motion and projection

[Timeline](motion.md) and orbit callbacks `(t,i)` animate transforms, eye/target, intrinsics and light direction with fixed topology. Example `!camera eye=$(t=>[2*t,1,8]);`

`camera.project(point,degrees=0)` maps world XYZ to root `[u,v,sx,depth,sy,inView]` at a relative angle. Returns `null` outside depth range. `inView` excludes occlusion tests.

Inside a space, `getCTM()*[x,y,z]` maps local to world. Outside, draw a 2D marker using the last camera.

```vela
!vela 0.8;
svg "0 0 120 80" {
  !space3d { line 0 0 0 1 0 0 stroke=teal; }
  const p=camera.project([1,0,0]);
  if(p?.[5]) circle $p[0] $p[1] 3;
}
```

## Example · Orbit

```vela
!vela 0.8;
const V=[[-2,-1,0],[2,-1,0],[0,2,0],[0,0,2]];
const F=[[0,1,3],[1,2,3],[2,0,3],[0,2,1]];
svg "0 0 240 180" {
  !space3d eye="4 3 8" light="1 2 3" ambient=.3 orbit=360 dur=6s samples=36 {
    mesh $V $F fill=#168197 stroke=#13465c;
  }
}
```

## Related pages

- [Modeling](modeling.md) · solids, profiles, curves, projection
- [Shading](shading.md) · lights, materials, shadows, contours
- [Surfaces](surfaces.md) · artwork, UV mapping, clips
- [Interop](interop.md#meshes-and-pcm) · Three.js meshes
