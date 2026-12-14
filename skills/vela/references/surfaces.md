# VELA 0.5 · 3D surfaces and clips

Use `plane` or a UV mesh to attach SVG artwork to geometry. Use `clipId` to restrict a separate canvas-space overlay to a visible surface.

```vela
!vela 0.5;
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

The plane's XYZ origin is its lower left. Its 2D content starts at the upper left of the viewBox and grows downward. In `mesh $V $F uv=$UV { ... }` use one `[u,v]` per vertex, both in [0,1], with the origin at top left. Set `viewBox` to the artwork bounds. The default is `0 0 1 1` for a UV mesh and `0 0 width height` for a plane. Use solid, opaque faces and nondegenerate UV triangles. Pair UV data with a 2D child block. No nested 3D space.

`clipId=panel` creates a clip path in root coordinates. Give it a unique ID without `#`. The original surface still draws. A clipped overlay keeps its own coordinates as visibility changes.
