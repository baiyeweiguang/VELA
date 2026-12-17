Compile-time SVG/audio. Browser runs animations/CSS/scripts.

`!vela 0.6;` then imports. One svg root. Keep case, order, units, unique IDs. `tag key=value;` or `tag {children}`. Quote keywords. Macros capture xmlns:prefix.

Bare, JSON or `"""raw"""`. XML escaped. `tag {|literal text|}` preserves whitespace and $ (style/script too). For `|}` use `{=|...|=}`. `!text $s;` !cdata !comment !pi.

Optional positions first.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

Unquoted $name or $(expr). Last value wins at first position (...pen stroke=blue).

```vela
!vela 0.6;
import {sine,gain,fade} from "std:audio";
macro hit(x,ts){
  !timeline $ts{circle $x 10 5{animate r values=$(t=>9-4*t);}}
  !sound $ts $(fade(gain(sine(440hz),-12db),.2));
}
svg{hit(10,[0,.05,.2]);}
```

`!sound [track] duration $fn [begin=time];` in svg outside repeats. Track 0–255 (default 0), s/ms. Default begin from timeline or 0. fn(localSeconds,index) → number or [L,R]. sampleRate Hz.
`!timeline $ts` sets begin/duration from nondecreasing absolute seconds [start,...,end].

Frequency/gain accept numbers or mono callbacks. Other std:audio exports include deterministic noise(index,seed=0), mdct(data) for mono, sample(pcm,rate,2) for interleaved stereo.

`import {read} from "std:image";` embeds PNG/JPEG/WebP via `image href=$(read("./a.png"));`
`import {mean} from "npm:d3-array";` (or `"./lib.mjs"`) needs `--node /abs/node`. Pass whole arrays. Trusted JS only (unsandboxed even in check).

JS subset with const/let, destructuring, spread, arrows, recursion, typeof, ?., ??, if/switch, loops including for...of. Functions compute, macros emit. No prototypes, regex or host globals.

- Math PI abs min max floor ceil round sqrt pow hypot log exp sin cos tan atan2. Seed Math.random() with `!seed 42;`, reset `!seed;`.
- Array.from/isArray. Arrays at includes join slice concat flat flatMap map filter reduce forEach find some every toSorted toReversed. push pop splice fill reverse sort mutate.
- Number String parseInt parseFloat. Numbers toFixed toString(radix). Strings slice padStart split trim literal replace/replaceAll. JSON.parse/stringify.
- Object.keys/values/entries/fromEntries/groupBy. new Map()/new Set() share size has delete clear. Map get/set. Set add.

Arrays for points, viewBox, stroke-dasharray, text positions, filter matrices, values, keyTimes, keySplines, keyPoints. Nest vectors. !timeline values/transform take (t,i) with t=i/samples or keyTimes in [0,1].

`const p=new Path2D(d),{x,y}=p.getPointAtLength(t*p.getTotalLength());`

transform accepts SVG strings, six-number arrays or `M=matrix(array)`. `M*N` (N first), `M*[x,y]`, `M*[x,y,z]`, M.T(), M.inverse(). Local/cumulative getLocalMatrix()/getCTM().

`!space3d{mesh $V $F;}` uses XYZ, zero-based indices. `import {box} from "std:3d";` (C++) enables `mesh ...(box());`. !camera, !intrinsic first. 3D transform takes 16 column-major affine numbers or matrices. camera.project([x,y,z],degrees) → [u,v,sx,depth,sy,inView] or null. Animate !camera eye, !light direction or g transform in !timeline. !orbit takes keyTimes. clipId exports visible clipPath. SVG on `plane x y z width height {...}` or `mesh $V $F uv=$UV {...}` ([u,v] per vertex, 0–1 from top left).
