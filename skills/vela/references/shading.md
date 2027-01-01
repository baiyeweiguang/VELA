# VELA · Lighting and line drawing

## Lights

[3D](space3d.md) uses hex colors. No imports needed. Choose `light="1 2 3" ambient=.3` (direction toward source) or `lights=$lamps` (array or per-frame callback).

```text
const lamps=[
  {type:"ambient",intensity:.3},
  {type:"point",position:[2,4,3],color:"#ffd289",intensity:1,decay:0}
];
```

## Materials and shadows

- `material=$({fill:"#322",emissive:"#f90"})` or `materials=$finishes` with one color or record per face. `groups` indexes finishes from zero per face.
- Directional or point lights pair `castShadow=true` with `receiveShadow=true` on a filled plane.

## Edges

`solid` and `hidden` meshes accept `contours="border crease"`.

| Selector | Edges |
|---|---|
| `silhouette` | Open boundaries and edges whose adjacent faces project to the same side |
| `border` | Open boundaries |
| `crease` | Face angle reaches `creaseAngle` (0–180°, default 30°), excluding coplanar edges |
| `material` | Different adjacent `groups` indices |

`hiddenStyle=$({stroke:"#789","stroke-dasharray":[3,2]})` also draws occluded edges.

## Example · Two finishes and a shadow

```vela
vela! 0.9;
import * as d3 from "std:3d";
import {box} from "std:3d";
const finishes=["#156774",{fill:"#bc4b25",specular:.35,shininess:24}];
const lamps=[{type:"ambient",intensity:.3},{type:"directional",direction:[2,4,3]}];
svg! "0 0 240 160" {
  d3.scene! camera=$({eye:[3,2,5],lights:lamps}) {
    emit! $({kind:"rect",x:-4,y:-3,z:-1,width:8,height:6,fill:"#eef3fc",receiveShadow:true});
    emit! $(d3.mesh(box(2,1,1),{materials:finishes,groups:[0,0,1,1,0,0],
      castShadow:true,contours:"silhouette crease",stroke:"#123"}));
  }
}
```
