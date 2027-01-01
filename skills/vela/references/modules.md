# VELA · Modules

## Syntax

```text
import { <name> [as <alias>], ... } from <module>;
import * as <alias> from <module>;
export function <name>(<parameters>) { fragment { <children> } }
export const <name> = <expression>;
export function <name>(<parameters>) { <statements> }
export macro <name>(<parameters>) { <children> }
```

Imports follow the header. File imports need a name. Static, read-only bindings, no cycles.

Only when a host SDK provides a function, declare `extern function add(a,b);` and call `add(20,22)`. Use `export extern` to expose it to imports. Register under the original module and name. Standalone CLI execution has no bindings. Keep browser scripts inside `svg!`.

| Example | Resolution |
|---|---|
| `from lights` | `from "./lights.vela"` beside importer |
| `from "../lib/night-sky.vela"` | Quoted path for directories or hyphens |
| `from "std:audio"` | [Synthesis and WAV input](audio.md) |

## Child values

Use `import * as ui from panels;` with `export function Panel(children=[]){ fragment { g! { for(const f of children){ emit! $f; } } } }`. Write `ui.Panel! { circle! 3 5 1; circle! 7 5 1; }`. An ordinary call computes a value. Submit an existing fragment with `emit! $f;`. Data blocks preserve all explicit values except undefined.

## Example · Two files

Libraries initialize once with imports, constants (including waves), functions and macros. Random draws and camera queries belong inside calls. Macros capture library bindings but emit in the caller's context and timeline. Expanded IDs must be unique.

### `lights.vela`

```vela lights.vela
vela! 0.9;
const glow="#ed943f";
export const radius=8;
export function slot(i){return 20+30*i;}
export macro lantern(x,y,r=radius){
  ellipse! $x $y $r $(r*1.2) fill=$glow;
  rect! $(x-r/2) $(y-r*1.2) $r 2 fill=#702f2f;
}
```

### `main.vela`

```vela main.vela
vela! 0.9;
import { lantern as lamp, slot } from lights;
svg! "0 0 100 40" {
  for(let i=0;i<3;i++){ lamp(slot(i),20); }
}
```

After editing either file, `vela export main.vela --stats` reports incremental work.
