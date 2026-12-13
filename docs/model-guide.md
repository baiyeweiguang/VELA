VELA is a compile-time language that emits SVG/XML. Variables, functions, loops and macros execute during compilation. Emitted SVG animations, CSS and literal scripts retain their normal browser behavior.

Use `!vela 0.3;`. Emit one svg root. Preserve case, order, units and omissions. Write `tag key=value;` or `tag key=value { children }`. Quote keyword names. Declare xmlns:prefix. Macros capture declaration namespaces and never rename IDs. Keep IDs unique.

Bare values are literal. Use JSON strings or raw triple double quotes. Write actual characters. VELA escapes XML. Indentation emits no text. Preserve spaces with `!text " ";`. Use !comment, !cdata, !pi. Use !text or !cdata inside style/script.

Use any positional prefix without parentheses, then named attributes and spreads in any order.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

$name or $(expr) inserts a whole unquoted string or finite number. Spread ...name or ...(expr). Merge overrides inside objects first. Duplicate SVG attributes are errors.

```vela
!vela 0.3;
const pen={fill:"none",stroke:"navy","stroke-width":2};
macro dots(points,radius=6) {
  for (const [i,[x,y]] of points.entries()) {
    circle $x $y $(radius+i) ...pen;
  }
}
svg "0 0 100 40" width=100 height=40 {
  circle 20 20 8 ...({...pen,stroke:"blue"});
  dots([[40,20],[60,20],[80,20]]);
}
```

Use JS braces, semicolons, const/let, dense arrays, objects, computed keys, destructuring, defaults, rest/spread, functions, arrows, recursion, if/else, switch, for, for...of, while, do...while, typeof, ===, !==, ?., ?? and bitwise operators. Functions compute data. Emit nodes in visual loops or macros.

Built-ins only. No imports, prototypes, regex or host APIs.

- Math has PI E SQRT2 SQRT1_2 abs min max floor ceil round trunc sign sqrt cbrt pow hypot imul log log2 log10 exp sin cos tan asin acos atan atan2 sinh cosh tanh. Math.random() runs during compilation. `!seed 42;` seeds it. `!seed;` restores the initial seed.
- Number, Number.isFinite/isInteger, String, parseInt, parseFloat, JSON.parse/stringify. Numbers have toFixed and toString(radix).
- Strings have length slice padStart padEnd trim repeat startsWith endsWith includes split replace replaceAll (literal matches).
- Array.from/isArray. Arrays have length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every toSorted toReversed. push pop shift unshift splice fill reverse sort mutate.
- Object.keys/values/entries/fromEntries/groupBy and Map.groupBy. new Map() and new Set() share size has delete clear forEach. Map has get/set. Set has add. Their keys/values/entries and array equivalents return iterators with next().

Try `Math.max(...xs)`, `Array.from({length:6},(_,i)=>i*60)` and `n.toString(16).padStart(2,"0")`.

```vela
!vela 0.3;
const angle=30,frames=[1,0,1];
svg "0 0 100 100" {
  defs { linearGradient id=paint { stop 0 stop-color=gold; stop 1 coral; } }
  g transform="translate(20 30)" {
    rect 0 0 40 12 fill="url(#paint)" transform=$(`rotate(${angle} 50 50)`) {
      animate opacity dur=2s repeatCount=indefinite values=$(frames.join(";"));
    }
  }
  text 5 90 { !text "A & B"; }
}
```

In svg, `!space3d { mesh $V $F; }` uses XYZ, zero-based indices. Default view from (0,0,10) toward origin, 60° vertical FOV. Optional `!camera 4 3 8;` and `!intrinsic 400 400;` precede shapes and persist. Omit segments for smooth curves.
