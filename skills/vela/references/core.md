# VELA · Core

Start each UTF-8 `.vela` file with a version declaration such as `!vela 0.5;`. Current rules apply to every file. The entry emits one `svg` root. Compile-time code produces ordered SVG nodes and optional audio. Browsers run the emitted animations, CSS and literal scripts.

## Write a document

```vela
!vela 0.5;
const pen={fill:"url(#sky)",stroke:"#13465c","stroke-width":2};
function radius(i){return 4+2*i;}
macro row(n){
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
  row(4);
  text 55 46 text-anchor=middle font-size=10 "class"=caption {|Light & water|}
}
```

## SVG syntax

- Use `tag key=value;` for a leaf or `tag key=value { children }`. Separate fields with spaces. Preserve SVG names, case and units. Quote ambiguous XML names, e.g. `"class"=label`.
- Named attributes work for every SVG element. Positional values may cover any **leading** fields below. Put them first, then named attributes in any order. To skip a field, name the rest. `rect 10 20 height=40 width=80;` is valid. Use named attributes alone for unlisted elements.
- Header expressions run once from left to right. A repeated name keeps its first position and last value, as in `circle 20 20 8 ...pen stroke=blue;`. Only the final callback is sampled. Keep positional fields and namespace declarations unique. Remove unwanted keys before spreading. `undefined` does not omit them.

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

## Where expressions work

- Bare SVG values such as `red`, `#168197` and `2s` are literal. Use JSON double quotes for paths, spaces, punctuation and functions such as `fill="url(#sky)"` and `transform="translate(20 30)"`. Triple double quotes preserve raw content.
- Insert one complete value with `$r` or `$(r+2)`. A bare `1+2` stays literal. Quotes keep `"$r"` literal too. For computed strings use ``transform=$(`rotate(${angle} 50 50)`)``. Inside computation use plain variable names.
- Ordinary attributes take strings or finite numbers. Nonempty arrays work for `viewBox`, `points`, `stroke-dasharray`, text positions and filter matrices. Use `points=$([[0,0],[8,6],[12,0]])` on a polyline or a 4×5 array for `feColorMatrix` with `type=matrix`. Format other lists as strings unless documented.
- Use `tag {|literal text|}` for a single text child. VELA preserves whitespace, braces, comments, `$` and backslashes and escapes XML on output. Write CSS in `style {|…|}` and browser JavaScript in `script {|…|}`. No trailing semicolon.
- The first `|}` closes the block even inside a string. If the text contains it, use `{=|…|=}` with matching counts of `=`, adding more as needed.
- For computed text or mixed children use an ordinary block, e.g. `text 5 20 { !text $label; tspan {|!|} }`. Use `!text " ";` for an explicit space and `!cdata` for an actual CDATA section.
- Bind namespace prefixes with `xmlns:prefix`. Macros capture namespaces where declared. Forward references work. Keep IDs unique after expansion and ensure all local references resolve.

## Share data with a browser script

`script {|…|}` runs in the browser and cannot read VELA bindings. Use `JSON.stringify` at compile time and `!text` to emit a JavaScript declaration before the script that uses it. The browser gets a snapshot of the JSON data.

```vela
!vela 0.5;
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

Use `const` or `let`, explicit semicolons, `===` and `!==`. Use braces for branches and loops. Use `for...of` over arrays or `Object.entries(obj)`. Destructuring, spread, arrows, templates, closures, recursion, `?.` and `??` work. Use dense arrays. No host APIs, classes, `this`, prototypes, regex or async.

Functions and callbacks compute values. Start a return expression on the same line as `return`. Emit nodes in visual blocks, loops or `macro` bodies. Call a macro as a statement, e.g. `row(4);`. Use a visual loop for repeated nodes. A `map` or `forEach` callback cannot emit them.

Prefer these built-ins. For unlisted methods, use a loop or compose the operations below.

- Math PI abs min max floor ceil round sign sqrt pow hypot log exp sin cos tan asin acos atan atan2 random. Trig uses radians. `!seed 42;` resets the `Math.random()` sequence.
- Array.from/isArray. Arrays length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every entries toSorted toReversed. push pop splice fill reverse sort mutate.
- Number String parseInt parseFloat Number.isFinite/isInteger. Numbers toFixed toString(radix). Strings slice split padStart trim repeat replace/replaceAll (literal).
- Object.keys/values/entries/fromEntries/groupBy. JSON.parse/stringify. new Map()/new Set() share size has delete clear keys values entries. Map get/set. Set add.
