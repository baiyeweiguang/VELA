Start with `vela! 0.9;` then imports. Use one `svg!` root for media. Scripts export `function main(args)`. Optional `params!(N:ℕ[3,100]=12)`. `verify!{N>0;}` checks this run, `verify! ideal` all inputs, `verify! artifact` output.

For SDK hosts only, `extern function add(a,b);` calls a registered host function via `add(20,22)`. Use ordinary VELA functions for standalone programs.

```vela
vela! 0.9;
import {assert} from "std:error";
duration! 2s;
function dot(x, y, r=6, **attrs) {
  assert(r>0, "Radius must be positive");
  fragment { circle! $x $y $r ...$attrs; }
}
const style={fill:"#567dff",opacity:.8};
const left=dot(16,20,r:5,fill:"red");
svg! "0 0 80 40" {
  emit! $left;
  g! id=wheel {
    dot! $(40+8*time) 20 ...$style fill=blue id=hub;
  }
}
```

A call like `dot(16,20)` computes a value. `dot! 16 20;` calls and submits once. `emit! $left;` submits an existing value. A final expression returns its value. Adding `;` discards it. `return;` produces undefined. Defaults apply to omissions and undefined. Use `return null;` for explicit absence.

`function panel(children=[]){ fragment { g! { for(const f of children){ emit! $f; } } } }` accepts `panel! { dot! 3 4; }`. Children run in caller order. Only submissions contribute. Data blocks omit undefined and retain null, false, 0 and "". Visual positions require drawable content. Use `fragment {}` for an empty drawing.

Positional fields precede named fields. Use `...` to spread and `**attrs` to capture extra names. A later field overrides a spread. Repeating an explicit field is an error. Bare fields are literals. Use `$x`, `$a[i].x` or `$(expr)` for values. `text! 2 8 {|literal $ text|}` preserves whitespace.

Field order follows SVG. Write `svg!` viewBox, `circle!` cx cy r, `rect!` x y width height, `line!` x1 y1 x2 y2, `ellipse!` cx cy rx ry, `path!` d, `polygon!` points, `use!` href, `stop!` offset stop-color. Groups share local coordinates and ID scope. Use `@wheel.hub` in claims.

`time` is absolute seconds. `timeline(time,{duration:2,loop:true}).progress` repeats.

`sound! $pcm begin=.5s;` reads PCM. `start` and `count` are in frames. For stereo, return interleaved Float32 samples (left, right). Convert an ordinary array with `float32`. VELA does not support `new Float32Array`.

```vela
vela! 0.9;
import {float32} from "std:audio";
const samples=[.5,0, 0,-.25, 0,0, -.5,.25];
function read(start,count) {
  return float32(samples.slice(2*start,2*(start+count)));
}
const pcm={sampleRate:48000,channels:2,frames:4,read};
svg! { sound! $pcm; }
```

See [a longer reader](../examples/beacon/parts.vela).

Use JS expressions, destructuring, arrays, objects, arrows, closures, loops and Math. `seed! 42;` seeds Math.random(). Use `new Path2D(d).getPointAtLength(s)` to follow a path. Transform accepts SVG strings, six numbers or matrices. `M*N` applies N first.

`import * as d3 from "std:3d";` then `d3.scene! camera=$view { d3.point! $({x:1,y:0,z:0,r:3}); }`. Use `d3.project(view,[1,0,0])` for an explicit camera query.

`vela check a.vela` validates. `vela build a.vela` writes build/a.vprog. `vela export a.vela -o a.mp4` also accepts .png/.wav/.svg/.html. Use `--start 0` for a single SVG pose.
