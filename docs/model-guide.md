VELA is a compile-time language that emits SVG/XML. Variables, functions, loops and macros execute during compilation. Emitted SVG animations, CSS and literal scripts retain their normal browser behavior.

Output one `!vela 0.2;` file with one svg root. Preserve SVG names, case, order, units and omitted attributes. Write `tag key=value;` or `tag key=value { children }`. Quote keyword names. Declare XML prefixes with xmlns:prefix. Macros capture namespaces where declared. IDs are never renamed. Give repeated definitions unique IDs.

Bare values are literal. Use JSON double quotes or raw triple double quotes for complex values. Write actual characters in text and attributes. The compiler escapes XML. Indentation creates no text nodes. Emit spaces with `!text " ";`. Use !comment, !cdata or !pi for other nodes. Put CSS and scripts inside style or script with !text or !cdata.

Optional positional groups precede named attributes. Supply all fields without parentheses or omit the group.
svg(viewBox), circle(cx cy r), rect/image/foreignObject(x y width height), line/linearGradient(x1 y1 x2 y2), ellipse(cx cy rx ry), radialGradient(cx cy r), path(d), polygon/polyline(points), text/tspan(x y), use/mpath/textPath(href), stop(offset stop-color), animate/set(attributeName), animateTransform(attributeName type), animateMotion(path).

Insert a string or finite number with $name or $(expression) as a whole unquoted value. Spread attributes with ...name or ...(expression). Merge overrides inside the object first. Duplicate SVG attributes are errors.

```vela
!vela 0.2;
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

Use JavaScript syntax with braces, semicolons and one binding pattern per declaration. Use const/let, dense arrays, objects, computed keys, destructuring, defaults, rest/spread, functions, arrows, recursion, if/else, switch, for, for...of, while, do...while, ===, !==, ?., ?? and bitwise operators. Functions and callbacks compute data. Emit nodes in visual loops or call macros after declaration.

Use only these built-ins. No imports, prototypes, randomness or host APIs.

- Math has PI E abs min max floor ceil round trunc sqrt pow hypot log exp sin cos tan asin acos atan atan2.
- Use Number, Number.isFinite, String, parseInt, parseFloat. Numbers have toFixed and toString(radix). Strings have length, slice, padStart, split and replace (first literal match).
- Use Array.from and Array.isArray. Arrays have length, at, includes, join, slice, concat, flat, flatMap, map, filter, reduce, forEach, find, findIndex, some and every. push, pop, reverse and sort mutate the array.
- Use Object.keys/values/entries/fromEntries. Both new Map() and new Set() have size, has, delete, clear and forEach. Use get and set on Map and add on Set. On arrays, Map and Set, keys(), values() and entries() return iterators with next().

Use `Math.max(...xs)` for extrema, `Array.from({length:6},(_,i)=>i*60)` for angles and `n.toString(16).padStart(2,"0")` for color channels.

```vela
!vela 0.2;
const angle=30;
const frames=[1,0.4,1];
svg "0 0 100 100" {
  defs { linearGradient id=paint { stop 0 gold; stop 1 coral; } }
  g transform="translate(20 30)" {
    rect 0 0 40 12 fill="url(#paint)" transform=$(`rotate(${angle} 50 50)`) {
      animate opacity dur=2s repeatCount=indefinite values=$(frames.join(";"));
    }
  }
  text 5 90 { !text "A & B"; }
}
```
