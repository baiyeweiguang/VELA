# VELA 0.5 · Modules

Use only when the task provides modules or asks for several files. Start each with the same version header. Put static named imports first. Use relative `.vela` paths with `/` from the importing file. Supply every dependency.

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
import { lantern as lamp, slot } from "./lights.vela";
svg "0 0 100 40" {
  !timeline dur=2s repeatCount=indefinite {
    for(let i=0;i<3;i++){ lamp(slot(i),20); }
  }
}
```

- Library top level allows imports, `const`, `function` and `macro`. Prefix public declarations with `export`. Imports are read-only. Defaults, wildcard imports, cycles and dynamic loading are unsupported.
- Initialize once. Move randomness, camera queries, drawing and `!sound` into calls. Share waveforms or `mdct(data)` through constants, schedule notes with macros.
- A macro sees its module's variables and the caller's timeline and drawing context. Keep SVG IDs unique across calls. Draw mutually occluding parts in one `!space3d`. Compile the entry file.
