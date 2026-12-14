Single-file compile-time SVG/audio. Browsers run animations, CSS, scripts.

`!vela 0.5;` then one svg root. Keep case, order, units, unique IDs. `tag key=value;` or `tag key=value { children }`. Quote keywords. Macros capture xmlns:prefix.

Bare literals, JSON or raw `"""..."""` strings. XML auto-escaped. Spaces via `!text " ";`. !comment, !pi. style/script take !text or !cdata.

Optional positions before named attributes.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

Unquoted $name or $(expr). Avoid duplicate attributes via ...({...pen,stroke:"blue"}).

```vela
!vela 0.5;
macro hit(x,b){
  circle $x 10 5{animate r values="9;5" begin=$b dur=.2s;}
  !sound .2s $(s=>(.2-s)*Math.sin(2765*s)) begin=$b;
}
svg "0 0 60 20"{hit(10,0);hit(50,.3);}
```

In svg outside repeating timelines, `!sound [track] duration $fn [begin=time];` samples fn(localSeconds,index) → number or [L,R]. Tracks 0–255 (default 0), s/ms. Absolute begin inherits !timeline begin or 0. sampleRate in Hz, deterministic noise(index,seed=0).

`mdct([[rate,hop,Q],...groups])` → mono fn. Group `[startFrame,dB,frames,noiseBands?]`, frame `[ΔdB,...runs]` every hop/rate seconds. Run `[k,...q]` sets consecutive bins from k, integer |q|≤Q. Bin k at (k+.5)*rate/(2*hop) Hz.

JS subset with const/let, destructuring, spread, arrows, recursion, typeof, ?., ??, if/switch, loops including for...of. Functions compute, macros emit. No prototypes, regex or host APIs.

- Math PI abs min max floor ceil round sqrt pow hypot log exp sin cos tan atan2. Seed Math.random() with `!seed 42;`, reset `!seed;`.
- Array.from/isArray. Arrays at includes join slice concat flat flatMap map filter reduce forEach find some every toSorted toReversed. push pop splice fill reverse sort mutate.
- Number String parseInt parseFloat. Numbers toFixed toString(radix). Strings slice padStart split trim replace/replaceAll (literal). JSON.parse/stringify.
- Object.keys/values/entries/fromEntries/groupBy. new Map()/new Set() share size has delete clear. Map get/set. Set add.

Arrays for points, viewBox, stroke-dasharray, text positions, filter matrices, values, keyTimes, keySplines, keyPoints. Nest vectors. !timeline values/transform take (t,i) with t=i/samples or keyTimes in [0,1].

```vela
!vela 0.5;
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
