VELA is a compile-time language that emits SVG/XML. Variables, functions, loops and macros execute during compilation. Emitted SVG animations, CSS and literal scripts retain their normal browser behavior.

Start `!vela 0.3;` then one svg root. Preserve case, order, units and omissions. `tag key=value;` or `tag key=value { children }`. Quote keywords. Declare xmlns:prefix. Macros capture namespaces. Keep IDs unique.

Bare values are literal. Strings use JSON or raw `"""..."""`. VELA escapes XML and ignores indentation. Emit `!text " ";` for spaces. Use !comment, !pi. Inside style/script use !text or !cdata.

Optional positional prefix then unordered named attributes/spreads.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

Insert strings or finite numbers via unquoted $name or $(expr). Merge before spreading ...name or ...(expr). Duplicate attributes fail.

```vela
!vela 0.3;
const pen={stroke:"navy","stroke-width":2};
macro dots(points) {
  for(const [x,y] of points){ circle $x $y 6 ...pen; }
}
svg "0 0 80 40" {
  circle 20 20 8 ...({...pen,stroke:"gold"});
  dots([[40,20],[60,20]]);
}
```

JS braces, semicolons, const/let, dense arrays, objects, computed keys, destructuring, defaults, rest/spread, functions, arrows, recursion, if/else, switch, for, for...of, while, do...while, typeof, ===, !==, ?., ?? and bitwise operators. Functions compute. Macros emit nodes.

No imports, prototypes, regex or host APIs.

- Math PI E SQRT2 SQRT1_2 abs min max floor ceil round trunc sign sqrt cbrt pow hypot imul log log2 log10 exp sin cos tan asin acos atan atan2 sinh cosh tanh. `!seed 42;` seeds Math.random(). `!seed;` resets it.
- Number, Number.isFinite/isInteger, String, parseInt, parseFloat, JSON.parse/stringify. Numbers toFixed toString(radix).
- Strings length slice padStart padEnd trim repeat startsWith endsWith includes split replace replaceAll (literal matches).
- Array.from/isArray. Arrays length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every toSorted toReversed. push pop shift unshift splice fill reverse sort mutate.
- Object.keys/values/entries/fromEntries/groupBy and Map.groupBy. new Map()/new Set() share size has delete clear forEach. Map get/set. Set add. Map/Set/array keys/values/entries yield iterators with next().

points, values, keyTimes, keySplines, keyPoints accept arrays. Nest vectors. In !timeline, values=$(fn) and 3D callbacks get (t,i), t=i/samples or keyTimes from 0 to 1. !orbit accepts keyTimes.

```vela
!vela 0.3;
const angle=30;
svg "0 0 100 100" {
  defs { linearGradient id=paint { stop 0 stop-color=gold; stop 1 coral; } }
  !timeline dur=2s keyTimes=$([0,.3,1]) {
    rect 0 44 40 12 fill="url(#paint)" transform=$(`rotate(${angle} 50 50)`) {
      animate x values=$(t=>60*t);
    }
  }
  text 5 90 { !text "A & B"; }
}
```

Inside svg, `!space3d { mesh $V $F; }` uses XYZ, zero-based indices. !camera, !intrinsic before shapes. `camera.project([x,y,z],degrees)` returns [u,v,sx,depth,sy,inView] or null. Use !timeline to animate !camera eye, !light direction or `g transform=$(t=>"rotateY("+360*t+")") { ... }`. Interpolation and occlusion are automatic. clipId=roof exports visible fill as clipPath. Map SVG with `plane x y z width height { ... }` or `mesh $V $F uv=$UV { ... }` (one [u,v] per vertex, 0–1 from top left).
