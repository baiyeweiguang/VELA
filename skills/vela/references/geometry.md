# VELA 0.5 · Paths and matrices

Use `new Path2D(d)` on SVG path data. `getTotalLength()` returns local arc length. `getPointAtLength(s)` takes distance, clamps it to the path, and returns `{x,y}`. Sample nonempty paths only.

```vela
!vela 0.5;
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
