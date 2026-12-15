# VELA · Lighting, shadows and line drawing

Use the native 3D renderer (auto or cpp). Lighting and line styles work on manual meshes without importing any module. Hex colors only. Use a single `light` or a `lights` array, optionally a function returning the array per frame. A point light uses `{type:"point",position:[2,4,3],color:"#ffd289",intensity:1,decay:0}`. A shadow needs a directional or point light, a caster and a filled plane such as a rect.

```vela
!vela 0.5;
import {box,join,transform} from "std:3d";
const block=box(1);
const pair=join([block,transform(block,[1,0,0,0,0,1,0,0,0,0,1,0,1.4,0,0,1])]);
const lamps=[{type:"ambient",intensity:.3},{type:"directional",direction:[2,4,3]}];
svg "0 0 240 160" {
  !space3d eye="3 2 5" lights=$lamps {
    rect -4 -3 -1 8 6 fill=#eef3fc receiveShadow=true;
    mesh ...pair materials=$(["#156774",{fill:"#bc4b25",specular:.35,shininess:24}])
      castShadow=true contours="silhouette crease" stroke=#123;
  }
}
```

Use `material=$({fill:"#322",emissive:"#f90"})` for one material. For multiple materials, use one per face or supply `groups`, one zero-based material index per face. With solid or hidden meshes, combine `silhouette`, `border`, `crease` (default 30°, set `creaseAngle`) and `material` in `contours`. To draw occluded edges too, add `hiddenStyle=$({stroke:"#789","stroke-dasharray":[3,2]})`.
