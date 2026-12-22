# VELA · Surfaces and clips

## Forms

```text
plane <x> <y> <z> <width> <height> [<fields>] { <artwork> }
mesh $<vertices> $<faces> uv=$<coords> [<fields>] { <artwork> }
```

[3D](space3d.md) artwork uses solid opaque faces, no nested spaces. Plane origin is lower left in XYZ. Artwork and UV start at top left.

- `viewBox` defaults to `0 0 width height` for planes and `0 0 1 1` for UV meshes.
- `uv` requires artwork, one `[u,v]` in [0,1]² per vertex and nondegenerate UV triangles.
- `clipId=panel` creates `clip-path="url(#panel)"` for the visible surface. The overlay keeps root coordinates. The plane still draws.

## Example · Surface and overlay

```vela
!vela 0.8;
svg "0 0 200 150" {
  !space3d {
    plane -3 -2 0 6 4 viewBox="0 0 120 80" fill=#168197 clipId=panel {
      circle 60 40 22 fill=#efffff;
    }
    rect -.25 -3 1 .5 6 fill=#13465c;
  }
  path "M0 75H200" stroke=#ffa433 stroke-width=3 clip-path="url(#panel)";
}
```
