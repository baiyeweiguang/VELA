# VELA · Core

## Element syntax

```text
<tag> [<positional> ...] [<key>=<value> ...] ;
<tag> [<fields>] { <children> }
<tag> {|<literal text>|}
```

One SVG root. All versions use current syntax. Separate fields with spaces. Keep SVG spelling and units. Quote reserved names like `"class"`.

### Positional fields in order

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

`rect 10 20 height=40 width=80;` mixes a positional prefix with named fields. Other tags use names only. Headers evaluate left to right. Repeated names keep first position and last value (only the final callback runs). Positional and namespace fields must be unique.

## Values

| Form | Examples |
|---|---|
| Literal | `red`, `#168197`, `2s`, `1+2`, `"$r"`, `"url(#sky)"`. JSON strings or raw `"""a "b" c"""` |
| Whole value | `$items[i].color`, `$(radius(i))`, ``$(`rotate(${angle})`)`` |
| Spread | `...theme.pen`, `...styles[i]`. `undefined` retains the key |

Strings and finite numbers work throughout. Nonempty arrays also fit `viewBox`, `stroke-dasharray`, text positions, points and 4×5 `feColorMatrix` matrices.

```text
polyline $([[0,0],[8,6],[12,0]]) ...theme.pen fill=none;
```

## Text

```text
text 5 20 { !text $label; !text " "; tspan {|hello|} }
```

`!text` escapes XML. `!cdata` emits CDATA. Literal blocks preserve spaces, CSS and scripts with XML escaping. The first `|}` closes the block even inside strings. `{=|…|=}` permits embedded delimiters with matching counts of `=`. Blocks need no trailing semicolon.

## Computation and emission

```vela
!vela 0.8;
macro row(xs){
  for(const x of xs){
    if(x<0) continue;
    circle $x 5 2;
  }
}
svg { row([2,8,14]); }
```

Macros capture declaration namespaces and emit in the caller's context. Forward references work. Expanded IDs must be unique. Functions, `map` and `forEach` only compute. Start return values on the `return` line.

- `for...of` over dense arrays or `Object.entries(obj)`. Braces for declarations or multiple statements. Nearest unmatched `if` takes `else`.
- `const let function`, arrows, destructuring, spread, templates, closures, recursion, `?. ?? === !==` and semicolons. No host globals, classes, `this`, prototypes, regex or async.

### Built-ins

| Receiver | Members |
|---|---|
| `Math` | PI abs min max floor ceil round sign sqrt pow hypot log exp sin cos tan asin acos atan atan2 random. Radians. `!seed 42;` resets randomness |
| `Array` | from isArray |
| Array value | length at includes join slice concat flat flatMap map filter reduce forEach find findIndex some every entries toSorted toReversed |
| Mutating array | push pop splice fill reverse sort |
| Global | Number String parseInt parseFloat |
| `Number` / number value | isFinite isInteger / toFixed toString(radix) |
| String value | slice split padStart trim repeat replace replaceAll (literal) |
| `Object` / `JSON` | keys values entries fromEntries groupBy / parse stringify |
| `new Map()`, `new Set()` | size has delete clear keys values entries. Map adds get/set, Set adds add |

## Example · Attribute overrides

```vela
!vela 0.8;
const pen={stroke:"#13465c","stroke-width":2};
svg "0 0 100 40" {
  defs { linearGradient 0 0 0 1 id=sky { stop 0 #cefbf7; stop 1 #168197; } }
  for(let i=0;i<4;i++){
    circle $(14+24*i) 20 $(4+2*i) ...pen stroke-width=$(i+1) fill="url(#sky)";
  }
}
```

## Example · Browser data

A browser script can read a JSON snapshot of compile-time data.

```vela
!vela 0.8;
const colors=["#168197","#e86f47"];
svg "0 0 40 40" {
  circle 20 20 16 id=dot fill=$colors[0];
  script { !text $("const cfg="+JSON.stringify({colors})+";"); }
  script {|
    const dot=document.getElementById("dot");
    dot.onclick=()=>dot.setAttribute("fill",cfg.colors[1]);
  |}
}
```
