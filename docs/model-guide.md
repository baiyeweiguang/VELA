Compile-time SVG/audio. Browsers run animations, CSS, scripts.

`!vela 0.5;` then imports. One svg root. Keep case, order, units, unique IDs. `tag key=value;` or `tag key=value { children }`. Quote keywords. Macros capture xmlns:prefix.

Bare literals, JSON or raw `"""..."""` strings. XML auto-escaped. Spaces via `!text " ";`. !comment, !pi. style/script take !text or !cdata.

Optional positions precede named attributes.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

Unquoted $name or $(expr). Merge duplicates via ...({...pen,stroke:"blue"}).

```vela
!vela 0.5;
macro hit(x,ts){
  !timeline $ts{circle $x 10 5{animate r values=$(t=>9-4*t);}}
  !sound $ts $(s=>(.2-s)*Math.sin(2765*s));
}
svg{hit(10,[0,.05,.2]);}
```

`!sound [track] duration $fn [begin=time];` in svg outside repeats. Track 0–255 (default 0), s/ms. Inherit timeline begin or use 0. fn(localSeconds,index) → number or [L,R]. sampleRate Hz.
`!timeline $ts` takes nondecreasing absolute seconds [start,...,end], replacing duration and begin.

`import {sine,gain,fade,noise,mdct} from "std:audio";` after header. `!sound .2s $(fade(gain(sine(440),.15),.2));` Pass seconds to fade, Hz to sine. Frequency and gain accept numbers or mono callbacks. noise(index,seed=0) is deterministic. mdct(data) returns a mono wave.

JS subset with const/let, destructuring, spread, arrows, recursion, typeof, ?., ??, if/switch, loops including for...of. Functions compute, macros emit. No prototypes, regex or host APIs.

- Math PI abs min max floor ceil round sqrt pow hypot log exp sin cos tan atan2. Seed Math.random() with `!seed 42;`, reset `!seed;`.
- Array.from/isArray. Arrays at includes join slice concat flat flatMap map filter reduce forEach find some every toSorted toReversed. push pop splice fill reverse sort mutate.
- Number String parseInt parseFloat. Numbers toFixed toString(radix). Strings slice padStart split trim literal replace/replaceAll. JSON.parse/stringify.
- Object.keys/values/entries/fromEntries/groupBy. new Map()/new Set() share size has delete clear. Map get/set. Set add.

Arrays for points, viewBox, stroke-dasharray, text positions, filter matrices, values, keyTimes, keySplines, keyPoints. Nest vectors. !timeline values/transform take (t,i) with t=i/samples or keyTimes in [0,1].

```vela
!vela 0.5;
const p=new Path2D("M0 0L90 20");
svg{!timeline dur=2s{circle 0 0 4 transform=$(t=>{
  const {x,y}=p.getPointAtLength(t*p.getTotalLength());
  return [1,0,0,1,x,y];
});}}
```

transform accepts SVG strings, six-number arrays or `M=matrix(array)`. `M*N` (N first), `M*[x,y]`, `M*[x,y,z]`, M.T(), M.inverse(). Local/cumulative getLocalMatrix()/getCTM().

`!space3d{mesh $V $F;}` uses XYZ, zero-based indices. With the C++ extension, `import {box} from "std:3d";` enables `mesh ...(box());`. !camera, !intrinsic first. 3D transform takes 16 column-major affine numbers or matrices. camera.project([x,y,z],degrees) → [u,v,sx,depth,sy,inView] or null. Animate !camera eye, !light direction or g transform in !timeline. !orbit takes keyTimes. clipId exports visible clipPath. SVG on `plane x y z width height {...}` or `mesh $V $F uv=$UV {...}` ([u,v] per vertex, 0–1 from top left).
