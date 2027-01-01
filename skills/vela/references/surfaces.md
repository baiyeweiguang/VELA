# VELA · Surfaces and clips

## Texture migration

A texture needs a provider that accepts a 2D fragment. Keep the original file when the migration report flags a plane or UV mesh. Verify the visible clip and referenced IDs before replacing the source.

[3D](space3d.md) artwork uses solid opaque faces, no nested spaces. Plane origin is lower left in XYZ. Artwork and UV start at top left.

- `viewBox` defaults to `0 0 width height` for planes and `0 0 1 1` for UV meshes.
- `uv` requires artwork, one `[u,v]` in [0,1]² per vertex and nondegenerate UV triangles.
- `clipId=panel` creates `clip-path="url(#panel)"` for the visible surface. The overlay keeps root coordinates. The plane still draws.

## Example · Clip and overlay

```vela
vela! 0.9;
import * as d3 from "std:3d";
svg! "0 0 200 150" {
  d3.scene! camera=$({eye:[0,0,10]}) {
    emit! $({kind:"rect",x:-3,y:-2,z:0,width:6,height:4,fill:"#168197",clipId:"panel"});
    emit! $({kind:"rect",x:-.25,y:-3,z:1,width:.5,height:6,fill:"#13465c"});
  }
  path! "M0 75H200" stroke=#ffa433 stroke-width=3 clip-path="url(#panel)";
}
```
