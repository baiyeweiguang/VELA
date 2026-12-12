VELA is a compile-time language that emits SVG/XML. Variables, functions, loops and macros execute during compilation. Emitted SVG animations, CSS and literal scripts retain their normal browser behavior.

Output one `!vela 0.2;` file with one svg root. Keep SVG names, case, order, IDs, units and omitted attributes. Write `tag name=value;` or `tag name=value { children }`. Bare values are literal. Use JSON double quotes or raw triple double quotes for complex values. Quote keyword names.

Write actual characters in text and attributes. The compiler escapes XML. Indentation creates no text nodes. Emit whitespace explicitly with `!text " ";`. Other nodes include !comment, !cdata and !pi.

Optional positional groups precede named attributes. Supply all fields without parentheses or omit the group.
svg(viewBox), circle(cx cy r), rect(x y width height), line(x1 y1 x2 y2), ellipse(cx cy rx ry), path(d), polygon(points), polyline(points), text(x y), animate(attributeName), animateTransform(attributeName type), animateMotion(path), mpath(href).

Insert a string or finite number with $name or $(expression) as a whole value. Quoted SVG values are literal.

```vela
!vela 0.2;
const radius=30;
svg "0 0 100 100" width=100 height=100 {
  circle 50 50 $radius fill=#197b92;
}
```

Use JavaScript syntax with braces, semicolons and one declaration pattern at a time. Use const/let, dense arrays, objects, destructuring, defaults, rest/spread, functions, arrows, recursion, if/else, switch, for, for...of, while, do...while, ===, !==, ?., ?? and bitwise operators. Functions compute data. Macros emit nodes after declaration. Spread attributes with ...name or ...(expression). Avoid duplicates.

```vela
!vela 0.2;
const pen={fill:"none",stroke:"navy","stroke-width":2};

macro dots(n) {
  for (let i=0;i<n;i++) {
    circle $(10+20*i) 20 6 ...pen;
  }
}

svg "0 0 100 40" { dots(5); }
```

Built-ins include Math (PI, trig, hypot, log, exp), Number, Number.isFinite, String, parseInt, parseFloat, toFixed, toString(radix), string.padStart/slice/split/replace, Array.from, array.push/pop/map/filter/reduce/forEach/sort/slice/join, Object.keys/entries/values, new Map and new Set. No imports, prototypes, randomness or host APIs.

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
