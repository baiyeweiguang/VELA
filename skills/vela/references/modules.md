# VELA · Modules

Imports follow each file’s version declaration. Versions may differ. `from lights` means `from "./lights.vela"` beside the importing file. For other directories or hyphens use quoted paths like `from "../lib/night-sky.vela"`. Supply all file dependencies. The [modeling library](modeling.md) uses `from "std:3d"` and works with `--no-imports`. Importing it anywhere in the dependency graph requires the VELA C++ extension at link time, even for unused names or `import {} from "std:3d";`. File imports require at least one name.

`lights.vela`

```vela lights.vela
!vela 0.5;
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

`main.vela`

```vela main.vela
!vela 0.5;
import { lantern as lamp, slot } from lights;
svg "0 0 100 40" {
  !timeline dur=2s repeatCount=indefinite {
    for(let i=0;i<3;i++){ lamp(slot(i),20); }
  }
}
```

- Libraries allow only imports, `const`, `function` and `macro` at top level. Mark public declarations `export`. Imports are static, named and read-only. No cycles.
- Libraries initialize once. Put randomness, camera queries, drawing and `!sound` inside calls. Share waveforms or `mdct(data)` via constants. Schedule notes with macros.
- Macros capture module variables and use the caller's timeline and drawing context. Keep SVG IDs unique. Draw mutually occluding parts in one `!space3d`.
- For incremental builds, rerun `python -m vela build main.vela --stats` on the entry after editing any dependency.
