# VELA · Paths and matrices

## Path2D

| Expression | Result |
|---|---|
| `new Path2D(d)` | SVG data or `[{type:"M",values:[0,0]}]` → path usable as `path $p` |
| `p.getPathData()` | Editable commands including arcs |
| `p.mapPoints((x,y)=>[x,y+2])` | Path with mapped absolute endpoints and controls |
| `p.getPointAtLength(p.getTotalLength()/2)` | Local `{x,y}` halfway along a nonempty path. Distances clamp to its length |

## Matrices

`matrix(data)` takes six SVG numbers or 16 column-major 3D numbers. `transform` also accepts six directly. 3D transforms must be affine and invertible.

```text
const world=getCTM()*[x,y], parent=getLocalMatrix()*[x,y];
const local=getCTM().inverse()*world;
```

Headers see the parent, blocks include their own element. `A*B` applies B first. `M*[x,y,z]` maps a 3D point. `M.T()` transposes.

## Example · Equal arc distances

```vela
vela! 0.9;
const d="M8 42 Q60 -24 112 42";
const pathData=new Path2D(d);
const move=matrix([1,0,0,1,0,4]);
svg! "0 0 120 54" {
  g! transform=$move {
    path! $d fill=none stroke=#168197;
    for(let i=0;i<=8;i++){
      const {x,y}=pathData.getPointAtLength(pathData.getTotalLength()*i/8);
      circle! $x $y 2 fill=#13465c;
    }
  }
}
```
