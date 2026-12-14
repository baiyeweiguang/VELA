Compile-time SVG/audio. Browsers run animations, CSS, scripts.

`!vela 0.4;` then one svg root. Keep case, order, units, unique IDs. `tag key=value;` or `tag key=value { children }`. Quote keywords. Macros capture xmlns:prefix.

Bare literals, JSON or raw `"""..."""` strings. XML auto-escaped. Spaces via `!text " ";`. !comment, !pi. style/script take !text or !cdata.

Optional positions before named attributes.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

Unquoted $name or $(expr). Avoid duplicate attributes via ...({...pen,stroke:"blue"}).

```vela
!vela 0.4;
macro hit(x,b){
  circle $x 10 5{animate r values="9;5" begin=$b dur=.2s;}
  !sound .2s $(s=>(.2-s)*Math.sin(2765*s)) begin=$b;
}
svg "0 0 60 20"{hit(10,0);hit(50,.3);}
```

In svg outside repeating timelines, `!sound [track_id] duration $fn [begin=time];` immediately samples fn(localSeconds,index) → number or [L,R]. Track 0–255 defaults to 0. Times in s/ms. Absolute begin inherits !timeline begin or 0. sampleRate (Hz), deterministic noise(index,seed=0).

JS const/let, arrays, objects, destructuring, spread, functions, arrows, recursion, if, switch, loops, for...of, typeof, ?., ??, bitwise. Functions compute. Macros emit. No imports, prototypes, regex or host APIs.

- Math PI E SQRT2 SQRT1_2 abs min max floor ceil round trunc sign sqrt cbrt pow hypot imul log log2 log10 exp sin cos tan asin acos atan atan2 sinh cosh tanh. Seed Math.random() via `!seed 42;`, reset via `!seed;`.
- Number.isFinite/isInteger Number String parseInt parseFloat JSON.parse/stringify. Numbers toFixed toString(radix).
- Strings length slice padStart padEnd trim repeat startsWith endsWith includes split replace replaceAll (literal).
- Array.from/isArray. Arrays length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every toSorted toReversed. push pop shift unshift splice fill reverse sort mutate.
- Object.keys/values/entries/fromEntries/groupBy, Map.groupBy. new Map()/new Set() share size has delete clear forEach. Map get/set. Set add. Map/Set/array keys/values/entries iterators have next().

Arrays for points, viewBox, stroke-dasharray, text positions, filter matrices, values, keyTimes, keySplines, keyPoints. Nest vectors. !timeline values/transform take (t,i) with t=i/samples or keyTimes in [0,1].

```vela
!vela 0.4;
const p=new Path2D("M10 20Q50 0 90 20");
svg "0 0 100 40" {
  !timeline dur=2s { circle 0 0 4 transform=$(t=>{
    const {x,y}=p.getPointAtLength(t*p.getTotalLength());
    return [1,0,0,1,x,y];
  }); }
}
```

transform takes SVG strings, six-number arrays or matrices. `M=matrix(array)` supports `M*N` (N first), `M*[x,y]`, `M*[x,y,z]`, M.T(), M.inverse(). Local/cumulative getLocalMatrix()/getCTM().

`!space3d { mesh $V $F; }` uses XYZ, zero-based indices. Set !camera, !intrinsic first. transform takes 16 column-major affine numbers or matrices. camera.project([x,y,z],degrees) returns [u,v,sx,depth,sy,inView] or null. Animate !camera eye, !light direction or g transform in !timeline. !orbit takes keyTimes. clipId exports visible fill as clipPath. Map SVG with `plane x y z width height { ... }` or `mesh $V $F uv=$UV { ... }` (one [u,v] per vertex, 0–1 from top left).
