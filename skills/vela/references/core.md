# VELA · Core

Use UTF-8. All versions follow current rules. VELA compiles SVG and optional audio. Browsers run animations, CSS and scripts.

```vela
!vela 0.6;
const pen={fill:"url(#sky)",stroke:"#13465c","stroke-width":2};
function radius(i){return 4+2*i;}
macro row(n=4){
  for(let i=0;i<n;i++){
    circle $(16+26*i) 18 $(radius(i)) ...pen stroke-width=$(i+1);
  }
}
svg "0 0 110 54" {
  style {|.caption { fill: #13465c }|}
  defs {
    linearGradient 0 0 0 1 id=sky {
      stop 0 stop-color=#cefbf7;
      stop 1 #168197;
    }
  }
  row();
  text 55 46 text-anchor=middle font-size=10 "class"=caption {|Light & water|}
}
```

## SVG syntax

- Write `tag key=value;` or `tag key=value { children }`. Separate fields with spaces. Keep SVG names, case and units. Quote ambiguous names like `"class"`.
- Use leading positional fields below, then named fields in any order, e.g. `rect 10 20 height=40 width=80;`. Unlisted elements take named attributes only.
- Headers evaluate once, left to right. Repeated names keep their first position and last value. Only the last callback is sampled. Keep positional fields and namespace declarations unique. Remove unwanted keys before spreading, since `undefined` keeps the key.

```text
svg viewBox
rect/image/foreignObject x y width height
circle/radialGradient cx cy r
ellipse cx cy rx ry
line/linearGradient x1 y1 x2 y2
path d
polygon/polyline points
text/tspan x y
use/mpath/textPath href
stop offset stop-color
animate/set attributeName
animateTransform attributeName type
animateMotion path
```

## Values and text

- `red`, `#168197`, `2s`, `1+2` and `"$r"` are literal. Use JSON double quotes for paths, spaces and punctuation, e.g. `fill="url(#sky)"`. Triple double quotes preserve raw content.
- Compute a whole value with `$r`, `$(r+2)` or ``transform=$(`rotate(${angle} 50 50)`)``. Use plain names inside expressions.
- Attributes take strings or finite numbers. Nonempty arrays also work for `viewBox`, `stroke-dasharray`, text positions, `points=$([[0,0],[8,6]])` and 4×5 `feColorMatrix` matrices. Format other lists as strings unless documented.
- `tag {|text|}` preserves literal text, CSS or JavaScript and escapes XML. Omit the trailing semicolon. The first `|}` closes even inside strings. Use `{=|…|=}` with more matching `=` as needed.
- Mix children with `text 5 20 { !text $label; tspan {|!|} }`. Use `!text " ";` for spaces and `!cdata` for CDATA.
- Macros capture `xmlns:prefix` bindings where declared. Forward references work. Local IDs must resolve uniquely after expansion.

## Browser data

Browser scripts cannot read VELA bindings. Emit a JSON snapshot first.

```vela
!vela 0.6;
const colors=["#168197","#e86f47"];
svg "0 0 40 40" {
  circle 20 20 16 id=dot fill=$(colors[0]);
  script { !text $("const cfg="+JSON.stringify({colors})+";"); }
  script {|
    const dot=document.getElementById("dot");
    dot.onclick=()=>dot.setAttribute("fill",cfg.colors[1]);
  |}
}
```

## Compute and emit

Use `const` or `let`, semicolons, `===`, `!==` and braces around branch and loop bodies. Iterate dense arrays or `Object.entries(obj)` with `for...of`. Destructuring, spread, arrows, templates, closures, recursion, `?.` and `??` work. No host globals, classes, `this`, prototypes, regex or async.

Functions and callbacks compute values. Start return expressions on the `return` line. Emit nodes in visual blocks, loops or macros. `map` and `forEach` callbacks cannot emit nodes. Call macros as statements. Here `row();` draws four circles by default and `row(2);` draws two.

Use these built-ins or a loop.

- Math PI abs min max floor ceil round sign sqrt pow hypot log exp sin cos tan asin acos atan atan2 random. Trig uses radians. `!seed 42;` resets the `Math.random()` sequence.
- Array.from/isArray. Arrays length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every entries toSorted toReversed. push pop splice fill reverse sort mutate.
- Number String parseInt parseFloat Number.isFinite/isInteger. Numbers toFixed toString(radix). Strings slice split padStart trim repeat replace/replaceAll (literal).
- Object.keys/values/entries/fromEntries/groupBy. JSON.parse/stringify. new Map()/new Set() share size has delete clear keys values entries. Map get/set. Set add.
