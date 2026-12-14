VELA is a compile-time language that emits SVG/XML. Variables, functions, loops and macros execute during compilation. Emitted SVG animations, CSS and literal scripts retain their normal browser behavior.

Start `!vela 0.3;` then one svg root. Preserve case, order, units and omissions. `tag key=value;` or `tag key=value { children }`. Quote keywords. Macros capture xmlns:prefix declarations. Keep IDs unique.

Bare values are literal. Use JSON strings or raw `"""..."""`. VELA escapes XML and ignores indentation. Emit `!text " ";` for spaces. Use !comment, !pi. In style/script use !text or !cdata.

Optional positional prefix, then unordered named attributes.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

Insert strings or finite numbers via unquoted $name or $(expr). Avoid duplicates by merging first, e.g. ...({...pen,stroke:"blue"}).

```vela
!vela 0.3;
const pen={fill:"none",stroke:"navy"};
macro dots(n) {
  for(let i=0;i<n;i++){ circle $(10+20*i) 10 6 ...pen; }
}
svg "0 0 100 20" { dots(5); }
```

JS braces and semicolons, const/let, dense arrays, objects, computed keys, destructuring, defaults, rest/spread, functions, arrows, recursion, if/else, switch, for, for...of, while, do...while, typeof, ===, !==, ?., ?? and bitwise operators. Functions compute. Macros emit. No imports, prototypes, regex or host APIs.

- Math PI E SQRT2 SQRT1_2 abs min max floor ceil round trunc sign sqrt cbrt pow hypot imul log log2 log10 exp sin cos tan asin acos atan atan2 sinh cosh tanh. Seed Math.random() via `!seed 42;`, reset via `!seed;`.
- Number.isFinite/isInteger, Number, String, parseInt, parseFloat, JSON.parse/stringify. Numbers toFixed toString(radix).
- Strings length slice padStart padEnd trim repeat startsWith endsWith includes split replace replaceAll (literal).
- Array.from/isArray. Arrays length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every toSorted toReversed. push pop shift unshift splice fill reverse sort mutate.
- Object.keys/values/entries/fromEntries/groupBy, Map.groupBy. new Map()/new Set() share size has delete clear forEach. Map get/set. Set add. Map/Set/array keys/values/entries yield iterators with next().

Arrays work for points, viewBox, stroke-dasharray, text positions, filter matrices, values, keyTimes, keySplines, keyPoints. Nest vectors. !timeline values/transform callbacks take (t,i) at t=i/samples or keyTimes in [0,1].

```vela
!vela 0.3;
const p=new Path2D("M10 20Q50 0 90 20");
svg "0 0 100 40" {
  !timeline dur=2s {
    circle 0 0 4 transform=$(t=>{
      const {x,y}=p.getPointAtLength(t*p.getTotalLength());
      return [1,0,0,1,x,y];
    });
  }
}
```

transform takes SVG strings, six-number arrays or matrices. `M=matrix(array)` supports `M*N` (N first), `M*[x,y]`, `M*[x,y,z]`, M.T(), M.inverse(). getLocalMatrix()/getCTM() give local/cumulative matrices.

`!space3d { mesh $V $F; }` uses XYZ and zero-based indices. Set !camera, !intrinsic before shapes. transform accepts 16 column-major affine numbers or matrices. camera.project([x,y,z],degrees) returns [u,v,sx,depth,sy,inView] or null. Animate !camera eye, !light direction or g transform in !timeline. !orbit accepts keyTimes. clipId exports visible fill as clipPath. Map SVG with `plane x y z width height { ... }` or `mesh $V $F uv=$UV { ... }` (one [u,v] per vertex, 0–1 from top left).
