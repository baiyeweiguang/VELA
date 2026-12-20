# VELA · Paths and matrices

`const p=new Path2D(d);` accepts SVG data or `[{type:"M",values:[0,0]},…]`. Use `path $p` directly. Map absolute endpoints and controls with `p.mapPoints((x,y)=>[x,y+2])`. For arcs, edit `p.getPathData()` and reconstruct. `getTotalLength()` returns local arc length. `getPointAtLength(s)` takes distance, clamps it to the path, and returns `{x,y}`. Sample nonempty paths only.

```vela
!vela 0.7;
const d="M8 42 Q60 -24 112 42";
const pathData=new Path2D(d);
const move=matrix([1,0,0,1,0,4]);
svg "0 0 120 54" {
  g transform=$move {
    path $d fill=none stroke=#168197;
    for(let i=0;i<=8;i++){
      const {x,y}=pathData.getPointAtLength(pathData.getTotalLength()*i/8);
      circle $x $y 2 fill=#13465c;
    }
  }
}
```

Use a six-number SVG array directly for `transform`. Wrap it in `matrix(...)` for arithmetic. `A*B` applies B first. `M*[x,y]` returns a point array. `M.T()` transposes and `M.inverse()` requires an invertible matrix. A 3D transform uses 16 column-major numbers and must be invertible and affine. Use `M*[x,y,z]` for a 3D point.

Use `getLocalMatrix()` for the enclosing element or `getCTM()` for the cumulative transform. In an element header these queries still refer to the parent. Inside its block they include the element.
