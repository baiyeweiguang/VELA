VELA is a compile-time language that emits SVG/XML. Variables, functions, loops and macros execute during compilation. Emitted SVG animations, CSS and literal scripts retain their normal browser behavior.

Start with `!vela 0.3;` and one svg root. Preserve case, order, units and omissions. Use `tag key=value;` or `tag key=value { children }`. Quote keywords. Declare xmlns:prefix. Macros capture declaration namespaces. Keep IDs unique.

Bare values are literal. Use JSON strings or raw triple double quotes. VELA escapes XML and ignores indentation. Emit spaces with `!text " ";`. Use !comment, !pi. Inside style/script use !text or !cdata.

Any positional prefix, then named attributes/spreads in any order.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

$name or $(expr) inserts a whole unquoted string or finite number. Spread ...name or ...(expr). Merge overrides before spreading. Duplicate attributes fail.

```vela
!vela 0.3;
const pen={fill:"none",stroke:"navy","stroke-width":2};
macro dots(points,radius=6) {
  for(const [x,y] of points){ circle $x $y $radius ...pen; }
}
svg "0 0 80 40" {
  circle 20 20 8 ...({...pen,stroke:"blue"});
  dots([[40,20],[60,20]]);
}
```

JS braces, semicolons, const/let, dense arrays, objects, computed keys, destructuring, defaults, rest/spread, functions, arrows, recursion, if/else, switch, for, for...of, while, do...while, typeof, ===, !==, ?., ?? and bitwise operators. Functions compute. Visual loops and macros emit nodes.

No imports, prototypes, regex or host APIs.

- Math PI E SQRT2 SQRT1_2 abs min max floor ceil round trunc sign sqrt cbrt pow hypot imul log log2 log10 exp sin cos tan asin acos atan atan2 sinh cosh tanh. `!seed 42;` seeds Math.random(). `!seed;` resets it.
- Number, Number.isFinite/isInteger, String, parseInt, parseFloat, JSON.parse/stringify. Numbers have toFixed and toString(radix).
- Strings length slice padStart padEnd trim repeat startsWith endsWith includes split replace replaceAll (literal matches).
- Array.from/isArray. Arrays have length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every toSorted toReversed. push pop shift unshift splice fill reverse sort mutate.
- Object.keys/values/entries/fromEntries/groupBy and Map.groupBy. new Map() and new Set() share size has delete clear forEach. Map has get/set. Set has add. Map/Set/array keys/values/entries return iterators with next().

points, values, keyTimes, keySplines, keyPoints accept arrays. Nest vectors. In !timeline, values=$(fn) receives (t,i) at t=i/samples including endpoints or explicit keyTimes.

```vela
!vela 0.3;
const angle=30,frames=[1,0,1];
svg "0 0 100 100" {
  defs { linearGradient id=paint { stop 0 stop-color=gold; stop 1 coral; } }
  !timeline dur=2s samples=24 repeatCount=indefinite {
    rect 0 0 40 12 fill="url(#paint)" transform=$(`rotate(${angle} 50 50)`) {
      animate opacity values=$frames;
      animate x values=$(t=>60*t);
    }
  }
  text 5 90 transform="translate(20 3)" { !text "A & B"; }
}
```

Under svg, `!space3d { mesh $V $F; }` uses XYZ and zero-based indices. Configure !camera and !intrinsic before shapes. `camera.project([x,y,z],degrees)` returns [u,v,sx,depth,sy,inView] or null. Wrap !space3d in !timeline for `!camera eye=$(t=>[t,1,9]);`, !light direction callbacks and `g transform=$(t=>"rotateY("+360*t+")") { ... }`. Put SVG on `plane x y z width height { ... }`.
