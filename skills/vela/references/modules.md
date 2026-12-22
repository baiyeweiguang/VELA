# VELA · Modules

## Syntax

```text
import { <name> [as <alias>], ... } from <module>;
export const <name> = <expression>;
export function <name>(<parameters>) { <statements> }
export macro <name>(<parameters>) { <children> }
```

Imports follow the header. File imports need a name. Static, read-only bindings, no cycles.

| Example | Resolution |
|---|---|
| `from lights` | `from "./lights.vela"` beside importer |
| `from "../lib/night-sky.vela"` | Quoted path for directories or hyphens |
| `from "std:audio"` | [Synthesis and WAV input](audio.md) |
| `from "./photo.mjs"`, `from "npm:d3-array"` | [Node](interop.md) |

## Example · Two files

Libraries initialize once with imports, constants (including waves), functions and macros. Random draws and camera queries belong inside calls. Macros capture library bindings but emit in the caller's context and timeline. Expanded IDs must be unique.

### `lights.vela`

```vela lights.vela
!vela 0.8;
const glow="#ed943f";
export const radius=8;
export function slot(i){return 20+30*i;}
export macro lantern(x,y,r=radius){
  ellipse $x $y $r $(r*1.2) fill=$glow {
    animate opacity values=$([.6,1,.6]);
  }
  rect $(x-r/2) $(y-r*1.2) $r 2 fill=#702f2f;
}
```

### `main.vela`

```vela main.vela
!vela 0.8;
import { lantern as lamp, slot } from lights;
svg "0 0 100 40" {
  !timeline dur=2s repeatCount=indefinite {
    for(let i=0;i<3;i++){ lamp(slot(i),20); }
  }
}
```

After editing either file, `vela build main.vela --stats` reports incremental work.
