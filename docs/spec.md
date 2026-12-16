# VELA language specification

**English** · [简体中文](spec_CN.md)

[Execution model](#1-execution-model) · [SVG structure and values](#2-svg-structure-and-values) · [Names and references](#3-names-namespaces-and-references) · [Data and expressions](#4-data-and-expressions) · [Bindings and control flow](#5-bindings-and-control-flow) · [Functions and macros](#6-functions-and-macros) · [Built-in APIs](#7-built-in-apis) · [JavaScript compatibility](#8-javascript-compatibility) · [3D space](#9-3d-space) · [Sound events](#10-sound-events) · [Modules](#11-modules) · [Grammar](#appendix-grammar-summary)

## 1 Execution model

VELA generates SVG/XML and optional audio at compile time. The parser checks the entire file, including branches that never run, and builds a syntax tree. The interpreter executes statements in order, evaluates expressions and emits nodes and sound events. The serializer writes XML in emission order without formatting whitespace. The browser runs the resulting SVG animation, CSS and literal scripts. Audio is generated separately. See [Media export](usage.md#media-export).

Files use UTF-8 and the `.vela` extension. A single leading BOM is allowed. Identifiers and XML names are case-sensitive.

Every file starts with a version declaration such as `!vela 0.5;`. The version consists of two sequences of decimal digits separated by a period. All files follow the current compiler rules. The declared version has no effect on syntax, available features or execution.

```vela
!vela 0.5;
const r=8;
svg "0 0 100 40" {
  circle 20 20 $r fill=#197b92;
  text 40 24 {|VELA|}
}
```

A structured document expands to exactly one `svg` root in the SVG namespace. Processing instructions, XML comments and text containing only spaces, tabs, carriage returns or line feeds may appear outside it.

Alternatively the version may be followed solely by `!raw-svg "entire document";`. It takes a double-quoted or triple-double-quoted string and leaves its contents unparsed.

File scope, ordinary element blocks and macro bodies are visual contexts. They can mix computations with nodes. Function bodies are computation contexts. Branches, loops and inner blocks inherit their context. Only executed visual statements emit nodes. Each iteration and macro call inserts its results at the current position.

Whitespace, `//` line comments and `/* … */` block comments may separate tokens. Source comments emit no XML nodes. Write semicolons explicitly where the grammar requires them. One optional semicolon may follow a function or macro declaration’s closing brace.

## 2 SVG structure and values

### 2.1 Element headers

`tag key=value;` denotes a leaf. `tag key=value { … }` contains child nodes. `tag key=value {|…|}` contains literal text (section 2.3). Element and attribute names may be any XML names. At the start of a visual statement, keywords, calls and assignments enter computation syntax. Double-quote ambiguous names, as in `"function" "class"=item;`. A standalone expression may be parenthesized.

Optional positional arguments follow the tag, then named attributes and spreads in any order. Separate the name and fields with whitespace. N arguments fill the first N fields in the table. To skip a field, supply subsequent fields by name. Unlisted elements accept only named attributes and spreads.

`stop 0 stop-color=#f5fbff;` sets `offset` to `0`. `rect 10 20 height=40 width=80;` sets `x` and `y` positionally, then height and width by name. `circle 15 r=4;` emits only `cx` and `r`. `circle 15 cx=10;` specifies `cx` twice and fails.

| SVG element | Positional fields |
| --- | --- |
| `svg` | `viewBox` |
| `rect`, `image`, `foreignObject` | `x y width height` |
| `circle` | `cx cy r` |
| `ellipse` | `cx cy rx ry` |
| `line` | `x1 y1 x2 y2` |
| `path` | `d` |
| `polygon`, `polyline` | `points` |
| `text`, `tspan` | `x y` |
| `use`, `mpath`, `textPath` | `href` |
| `stop` | `offset stop-color` |
| `linearGradient` | `x1 y1 x2 y2` |
| `radialGradient` | `cx cy r` |
| `animate`, `set` | `attributeName` |
| `animateTransform` | `attributeName type` |
| `animateMotion` | `path` |

### 2.2 Literals and inserted values

- Bare values contain ASCII letters, digits and `-+_./:#%@` only. `#197b92`, `2.5s` and `http://example.org` pass through verbatim. Quote values beginning with a comment opener or `...`.
- Double-quoted strings use JSON decoding. Triple-double-quoted strings preserve their contents up to the next triple double quote. Both treat `$` literally.
- `$name` and `$(expr)` each occupy a whole value. The identifier or opening parenthesis immediately follows `$`. Ordinary fields take strings or finite numbers. Sections 2.4, 2.5 and 9 describe fields accepting arrays, matrices and functions. Numbers use JavaScript decimal formatting. `r=1+2` emits `1+2` and `r=$(1+2)` emits `3`. Use literals to preserve spellings such as `.10`, `-0.00`, units or path data.
- `...name` or `...(expr)` spreads a plain object’s own fields into attributes. Keys must be valid QNames. Values follow the insertion rules. To omit a field, remove its key before spreading. `undefined` does not omit it.

Headers evaluate left to right. Except for function sampling in section 2.5, the compiler fixes each attribute string as it encounters the field. It then resolves names under section 3 and expands positional fields. Later mutations cannot change emitted attributes. Unspecified graphic attributes remain absent.

Positional arguments, explicit attributes and spreads together must yield unique names. Override in the object first, then spread once, as in `circle 20 20 8 ...({...pen,stroke:"blue"});`.

### 2.3 Text, escaping and special nodes

Write actual characters in text and attributes. The serializer handles XML escaping. Indentation between VELA statements generates no text nodes. Use `!text " ";` for an explicit space. Mixed content preserves leading and trailing whitespace and the order of all node types.

A **raw text block** `{|…|}` replaces the entire child block of an element. It emits one ordinary `!text` node, even for an empty body `{||}`. The body preserves all whitespace, quotes, backslashes, comments, braces and dollar signs. VELA performs no interpolation or parsing of the body. XML escaping still applies, so `<circle/>` inside the block is text. Use an ordinary block with `!text $value;` for computed text or to mix text with child elements.

The first exact `|}` ends the block, even inside a quoted string or comment. To include that sequence, use `{=|…|=}` or `{==|…|==}` and so on. Both delimiters must contain the same number of equals signs with no intervening spaces. Blocks do not nest. Omit the trailing semicolon.

```vela
!vela 0.5;
svg {
  style {|.label { fill: navy; }|}
  script {=|const marker = "|}";|=}
  text 5 20 "class"=label {
    !text "Hello ";
    tspan font-weight=bold {|VELA|}
    !text "!";
  }
}
```

| Node | Rule |
| --- | --- |
| `!text value;` | Ordinary text. Outside the root, only XML whitespace is allowed. |
| `!cdata value;` | CDATA must be inside an element and cannot contain `]]>`. |
| `!comment value;` | An XML comment cannot contain `--` or end with `-`. |
| `!pi target value;` | The processing instruction target is a static XML name other than `xml` in any case. Data cannot contain `?>`. |

Structured content uses the XML 1.0 character repertoire. CDATA, comment and processing instruction data cannot contain carriage returns. Elements such as `style` and `script` accept raw text blocks or ordinary blocks containing `!text` or `!cdata`. The browser interprets the resulting CSS or JavaScript.

### 2.4 Animation and arrays

`animate`, `animateTransform`, `animateMotion`, `mpath` and `set` emit the SVG elements of the same names. Strings pass through unchanged. In the SVG namespace, the following array forms also apply to positional arguments, named attributes and spreads.

| Element | Field | Input and output |
| --- | --- | --- |
| Any SVG element supporting the attribute | `viewBox` | `[x,y,width,height]` with nonnegative width and height |
| Same | `stroke-dasharray` | Nonnegative lengths, e.g. `[4,2,"1%"]` |
| Same | `transform`, `gradientTransform`, `patternTransform` | `[a,b,c,d,e,f]` or a 2D affine matrix, emitted as `matrix(...)` |
| `text`, `tspan` | `x`, `y`, `dx`, `dy`, `rotate` | Per-character lengths or numeric angles for `rotate`. Each animation frame may supply a list. |
| `feColorMatrix` | `values` | For `type=matrix` or omitted type, use four rows of five numbers or a flat array of 20. `saturate` and `hueRotate` take one number. `luminanceToAlpha` ignores this field. |
| `feConvolveMatrix` | `order`, `kernelMatrix` | `order` specifies width and height. One value means square, default 3×3. Supply a height-by-width array or a flat kernel of equal size. |
| `polygon`, `polyline` | `points` | `[[0,0],[5,8],[10,0]]` or `[0,0,5,8,10,0]` emits `0 0 5 8 10 0`. |
| `animate`, `animateTransform`, `animateMotion` | `values` | Each outer item is a key value. Vector components join with spaces. `[[0,10,20],[90,10,20]]` emits `0 10 20;90 10 20`. |
| Same | `keyTimes`, `keySplines` | A flat time list or four control coordinates per spline segment. Items or segments join with semicolons. |
| `animateMotion` | `keyPoints` | Flat array of path progress values matching the length of `keyTimes` |

Arrays must be nonempty. Static lists join with spaces and filter matrices flatten by row. Numeric fields accept finite numbers or single-number strings. Lengths can include units. Animation components are finite numbers or nonempty strings without semicolons. Numbers follow section 2.2. Arrays of color or path strings work directly. Each field snapshots its array at evaluation. Arbitrary SVG attributes do not expand arrays implicitly.

`keyTimes` is nondecreasing in [0,1] and begins at 0. Linear and spline animations with multiple times end at 1. Time-based interpolation needs as many values as times. `calcMode=spline` requires one `keySplines` entry per interval. Continuous interpolation requires matching `d` command structures and equal `points` counts. Use `calcMode=discrete` for different structures. Equal adjacent times switch immediately.

### 2.5 Timelines and function sampling

`!timeline` is a visual block for 2D content inside the root `svg`. It introduces block scope and emits nodes in order without a wrapper element. See [section 10](#10-sound-events) for how sounds use `begin`.

```vela
!vela 0.5;
svg "0 0 120 60" {
  !timeline dur=3s samples=60 repeatCount=indefinite {
    circle 60 30 6 fill=#197b92 {
      animate cx values=$(t=>60-48*Math.cos(2*Math.PI*t));
      animate cy values=$(t=>30-20*Math.sin(2*Math.PI*t));
      animate r values=$([6,10,6]) keyTimes=$([0,.35,1]);
    }
  }
}
```

- `!timeline $ts` takes absolute time marks. `ts` has 2–2049 nonnegative finite seconds in nondecreasing order, with the last greater than the first. The positional argument snapshots the values. The first gives `begin`, the difference between endpoints gives `dur` and subtracting the first then dividing by duration gives `keyTimes`. Thus `[1,1.25,1.75,2.25]` gives `begin=1 dur=1.25 keyTimes=$([0,.2,.6,1])`. Do not also specify `begin`, `dur`, `samples` or `keyTimes`.
- Named fields and spreads evaluate once on entry. `begin`, `dur`, `end`, `repeatCount`, `repeatDur`, `fill` and `restart` provide defaults for SVG animation elements and `set`. Explicit element attributes take priority. Timeline `dur` accepts positive SVG durations, `media` or `indefinite`. `repeatCount` accepts a positive number or `indefinite`. Omitted fields stay absent.
- Descendants, visual loops and called macros use the current timeline. Nested timelines have independent settings and restore the outer timeline on exit. A timeline may enclose `!space3d` under the root canvas (section 9.5). It leaves CSS and scripts unchanged.
- `samples=N` divides one cycle into N equal intervals. N is an integer from 1 to 2048, default 48. Samples use `t=i/N` for `i` from 0 through N, including both endpoints.
- `!timeline keyTimes=$([0,.2,.5,1])` and `!timeline keyTimes="0;.2;.5;1"` specify the same schedule. Supply 2–2049 nondecreasing times from 0 to 1 including both endpoints. Each marks a sample in the cycle. When specifying both `samples` and `keyTimes`, both must be valid and `keyTimes` determines sampling.
- Timeline sampling applies to function-valued `values`, 2D `transform` and 3D motion. Array and string `values` stay unchanged. Put `keyTimes` on the animation element to time those values.
- All three `animate*` elements accept `values=$(fn)` inside a timeline. Element `keyTimes` overrides the timeline and follows section 2.4. After evaluating the header, the compiler calls `fn(t,i)` in order, with zero-based index `i`, including a call for every repeated time. Each scalar, string or vector result is captured immediately. The function must ensure continuity at the ends of a loop.
- Callbacks use normal function scope and budgets and run only at compile time. Function sampling rejects `calcMode=paced`. Function-driven `animateMotion` defaults to explicit `linear`. With `discrete` and no explicit `keyTimes`, the compiler writes the actual sample times.

**Sampling 2D transforms**

Within a timeline, `transform=$(fn)` calls `fn(t,i)` on the same clock. Return an SVG transform string, six-element array or 2D affine matrix. The first matrix sets the base `transform`. Standard SVG `animateTransform` children precede explicit children. Duration defaults to 8 seconds and must be finite. Components share timeline timing. The first replaces the base value and the rest add in order. Static sequences retain only the base.

If each frame uses the same short transform list, translation, angle, scale and skew can interpolate directly. Matrix sequences interpolate by component. Decomposed angles inferred by inverse trigonometry use 13 significant digits. Explicit angles keep their precision. Two matrices cannot distinguish rotations differing by whole turns. Sample fast rotation densely enough that adjacent frames differ by less than 180°. Return `rotate(...)` strings to specify multiple turns. SVG `animateTransform` does not support `type=matrix`.

## 3 Names, namespaces and references

### 3.1 XML names

Element and attribute names are XML QNames. A prefixed name joins a prefix and local name with one `:`. Equality compares namespace URI and local name. Attributes with the same local name still conflict when two prefixes resolve to the same URI.

All `xmlns` declarations in a header apply to that element and its descendants regardless of field order. The compiler binds all declarations before resolving names. Ordinary unprefixed attributes have no namespace. Positional fields apply only to the corresponding SVG namespace elements.

The root scope predefines `xml`. An unprefixed `svg` root without a default namespace gets `xmlns="http://www.w3.org/2000/svg"`. A prefixed root does not implicitly set the default namespace for children. Prefixes must be bound, at most once per header. `xmlns=""` clears the default. A prefixed binding requires a nonempty URI. XML rules reserve `xml` and `xmlns`.

Macros capture XML scope at declaration. Top-level macros default to SVG. Where call-site bindings differ, expanded nodes add local declarations to retain original prefixes. Attribute spread keys resolve in the consuming element header.

### 3.2 IDs and local references

Macro expansion preserves IDs. Repeated gradients, clipping paths or masks need distinct IDs and matching references for each instance.

The compiler registers `id` and `xml:id` and recognizes `href="#id"`, `xlink:href`, `url(#id)` in common paint attributes and styles, and common SMIL time references in SVG `begin` and `end`. Forward references stay pending until defined. Duplicate IDs and unresolved references are reported at document completion. View specifications such as `#svgView(viewBox(0,0,50,50))` need no matching ID. Static checks neither load external resources nor infer references built by scripts.

## 4 Data and expressions

### 4.1 Primitive values

- Numbers use IEEE 754 binary64. Literals support decimal and scientific notation, `0x`, `0b`, `0o` and single underscores between digits, as in `0xff_80_00`. Computations may use `NaN`, `Infinity` and `-Infinity`. `0.1+0.2` converts to `"0.30000000000000004"`.
- Expression strings use single or double quotes with common escapes, `\xHH`, `\uHHHH` and `\u{codepoint}`. Backtick templates may span lines and interpolate `${expr}`. String `length`, indices, slices and match positions count UTF-16 code units. Out-of-bounds reads return `undefined`. Iteration uses Unicode code points, so `"a😀".length` is 3 and `Array.from("a😀").length` is 2.
- Booleans are `true` and `false`. `null` and `undefined` are distinct nullish values. Both, along with `false`, either signed zero, `NaN` and the empty string, are falsy. All other values, including empty arrays and objects, are truthy.
- Strict equality requires equal types. Objects, arrays, collections and functions compare by reference. `NaN` is unequal to itself and the signed zeros are equal. `includes`, Map keys and Set values use SameValueZero, which also treats two `NaN` values as equal.

### 4.2 Arrays and objects

Arrays `[a,b]` are dense, zero-based and contain `xs.length` items. Writes may replace an item or append at exactly the current length. Out-of-bounds reads return `undefined`. Array literals cannot contain holes. Skipping indices, writing negative indices or `length`, adding named fields and creating holes with `delete` are forbidden. In-place methods such as `splice` shift later items on removal.

Plain objects hold data fields with string keys. Read or write with `o.name` or `o["stroke-width"]`. Missing fields give `undefined`. Literals accept identifiers, strings, numbers, computed names `[expr]` and shorthand `{x}`. Each key evaluates and converts to a string before its value evaluates. Later fields override earlier ones. `__proto__` is forbidden.

Enumeration starts with canonical array-index keys (decimal 0–4294967294 without redundant leading zeros) in ascending numeric order. Remaining string keys follow first insertion order. `Object.keys` and similar methods return string keys.

`[...xs,x]` consumes iterable values in order. `{...base,[key]:value}` copies own enumerable fields and overrides matching keys. Both spreads are shallow, sharing nested references. Object spread ignores nullish values and uses index keys for arrays and strings. Read Map and Set contents through iteration.

### 4.3 Collections and iteration

`new Map(pairs)` stores values by key. `new Set(values)` keeps distinct values. Both iterate in insertion order. Updating a key retains its position. Deleting and adding again moves it to the end. Iteration and `forEach` skip entries deleted before their turn and visit entries added before completion.

`for...of`, array destructuring, array spread, argument spread and iterable APIs consume the following built-ins.

| Input | Values in order |
| --- | --- |
| Array | Values from index 0, reading the current length and item at each step |
| String | One string per Unicode code point |
| Map | `[key,value]` |
| Set | Distinct values |
| Built-in iterator | Remaining items from the current position, with no restart after exhaustion |

### 4.4 Operators and evaluation order

| Highest precedence first | Operators |
| --- | --- |
| Access, calls, postfix updates | `.key`, `[expr]`, `(args)`, `?.key`, `?.[expr]`, `?.(args)`, `++`, `--` |
| Prefix | `typeof`, `!`, `~`, `+`, `-`, `++`, `--` |
| Exponentiation | `**` associates right. Parenthesize a unary expression on the left. |
| Multiplication, division and remainder | `* / %` |
| Addition, subtraction and concatenation | `+ -` |
| Shifts | `<< >> >>>` |
| Relational | `< <= > >=` |
| Strict equality | `=== !==` |
| Bitwise AND, XOR and OR | `&` binds tighter than `^`, which binds tighter than `\|` |
| Short-circuit | `&&` binds tighter than `\|\|`. Parenthesize combinations of `??` with either. |
| Conditional | `condition ? yes : no` |
| Assignment | `= += -= *= /= %= **= <<= >>= >>>= &= ^= \|= &&= \|\|= ??=`, right-associative |

Bitwise operations truncate operands to 32 bits. Shifts use only the low five bits of the count. `>>>` shifts right unsigned. On `null` or `undefined`, `?.` skips the rest of an unbroken chain, including index and argument evaluation, returning `undefined`. Parentheses can end the chain. `??` evaluates the right operand only for a nullish left operand, preserving `0`, `false` and empty strings. Logical assignments write only when the corresponding operator evaluates the right side.

`typeof expr` returns `"undefined"`, `"boolean"`, `"number"`, `"string"`, `"function"` or `"object"`. For `null`, arrays, collections, matrices, path objects, `Math` and `JSON`, `typeof` returns `"object"`. Applying `typeof` to an undeclared identifier yields `"undefined"`. A declared but uninitialized binding raises `E_UNINITIALIZED`. Errors in member access and calls propagate normally. Macros cannot be values.

Ordinary binary operands evaluate left to right. A matrix on the left of `*` or `*=` triggers matrix multiplication as defined in section 7.8. Two ordinary arrays still use numeric multiplication. After primitive conversion, `+` concatenates if either operand is a string and adds numerically otherwise. Two strings compare in UTF-16 order. Other relational comparisons convert to numbers. `&&` and `||` return the decisive operand. A conditional evaluates only the chosen branch. Prefix updates return the new value, postfix updates the old one.

## 5 Bindings and control flow

### 5.1 Declarations and scope

Identifiers start with a letter, underscore or `$` and may then include digits. Reserved words cannot be bindings. `let` and `const` allow comma-separated bindings such as `const x=3,y=x*2,[u,v]=p;`. Initialization proceeds in order, so later entries can read earlier ones. `let x;` initializes to `undefined`. Constants and destructuring require initializers. `for...of` supplies values by iteration.

Each block has lexical scope. Variables, functions and macros share one namespace. Redeclarations in a scope are illegal. Inner scopes may shadow outer ones. Function declarations are available on block entry. Other declarations become readable upon initialization. `const` fixes the binding and still permits object mutation. Assignments and updates target writable bindings, plain object fields or legal array indices. Optional chains cannot be targets.

### 5.2 Destructuring

Nested patterns work in declarations, parameters, `for...of` and plain assignment. See section 6 for defaults and rest elements.

- `const [x,,z=0,...tail]=p;` consumes items in iteration order and skips the second. `tail` collects the remainder. Skips create no holes.
- `const {x,y:top=0,...style}=o;` binds `y` as `top` and copies unused own enumerable fields to `style`. Computed keys work as in `const {[key]:v,...rest}=o;`. Object destructuring rejects nullish inputs.
- `[x,y]=[y,x];` swaps existing variables. Parenthesize assignments starting with an object pattern, as in `({x,y}=point);`.

### 5.3 Branches, loops and jumps

Conditional and loop bodies use braces. `if` may have `else if` and `else` clauses. `while` tests first. `do { … } while (test);` runs once before testing. Ordinary `for` runs initialization, test, body and update. An omitted test is true. Comma-separated updates run left to right, as in `for(let i=0,j=n-1;i<j;i++,j--){…}`. `for...of` requires one declaration pattern without an initializer and binds each item to it. Each iteration gets distinct `for` loop `let` variables and `for...of` bindings, so closures capture iteration-specific values.

`switch` tests cases in order by strict equality. Execution falls through from a match until a jump or block end. If no case matches, it starts at the optional single `default`. All clauses share one block scope.

`break` exits the nearest loop or `switch`. `continue` advances the nearest loop to its update, next item or test. Neither can cross a function or macro boundary.

### 5.4 Random sequences

Each compilation has one independent pseudorandom sequence shared by initializers, functions, macros and callbacks in execution order. Only actual calls to `Math.random()` draw values. SVG stores the results and playback never resamples them.

- `!seed 42;` restarts the sequence at seed 42. `!seed $name;` and `!seed $(expr);` evaluate the seed in the current state before restarting. The seed must be an integer from 0 to 9007199254740991.
- `!seed;` returns to the initial seed. A caller-provided seed takes priority for this initial value. Otherwise the first explicit `!seed` before the first draw sets it. If neither exists, the first draw selects a seed automatically.
- `!seed` is a compile-time statement allowed at top level and inside elements, functions and macros. It emits no XML. The reset persists outside the block. Equal algorithms and seeds produce equal sequences. Resetting never refunds budget.

In these two rows of dots, corresponding x coordinates and radii match because each macro call starts at the same position in the sequence.

```vela
!vela 0.5;
macro row(y) {
  !seed 42;
  for (let i=0;i<8;i++) {
    const x=10+i*20+Math.random()*6,r=2+Math.random()*5;
    circle $x $y $r fill=#197b92;
  }
}
svg "0 0 166 60" { row(15); row(45); }
```

## 6 Functions and macros

Functions compute and return data, including other functions. They can take functions as arguments. Callbacks follow the same rules. Even `forEach` callbacks cannot directly emit nodes or sound events. Invoke a macro as a statement in a visual context to expand zero or more nodes in place or emit only sound events. Macros can take functions, compose and recurse. They must be declared before execution reaches the call and cannot be passed as values.

```vela
!vela 0.5;
const ink={stroke:"#145764","stroke-width":2};
function angle(i,n) { return i*360/n; }
macro ticks(n) {
  for (let i=0;i<n;i++) {
    line 0 90 0 $(i%5===0?78:85) ...ink transform=$(`rotate(${angle(i,n)})`);
  }
}
svg "-100 -100 200 200" { ticks(60); }
```

Functions may be declarations, expressions or arrows, e.g. `function(x){return x*x;}`, `x=>x*x` and `(x,i)=>{return x+i;}`. Closures read the current values of bindings in their definition environment. A function’s return expression must begin on the same line as `return`. Without a returned value the result is `undefined`. A macro may exit early only with `return;`.

Function, method and macro arguments each evaluate once from left to right. `f(0,...xs,1,...ys)` consumes each spread as it is encountered. Calls bind parameters independently.

Parameters and destructuring patterns initialize left to right. Defaults evaluate only for missing or `undefined` values and can read initialized parameters. `null`, `false` and `0` pass through unchanged. `...rest` collects remaining arguments or iterated items in an array, or remaining fields in object patterns. A rest element must be last with no default or trailing comma.

```vela
!vela 0.5;
macro dots({r=3,...attrs}={},...points) {
  for (const [x,y] of points) {
    circle $x $y $r ...attrs;
  }
}
svg "0 0 60 60" {
  dots({fill:"navy"},...[[10,20],[30,40]]);
}
```

## 7 Built-in APIs

In signatures, square brackets mark optional arguments and `...` marks multiple arguments. Methods depend on receiver type. Index and depth arguments convert to numbers. Finite values truncate toward zero and `NaN` counts as 0. Slices include the start and exclude the end, default to the whole sequence, count negative bounds from the end and clamp out-of-range bounds.

### 7.1 Numbers and conversion

Constants include `Math.PI`, `Math.E`, `Math.SQRT2` (√2) and `Math.SQRT1_2` (√½). Trigonometric functions use radians. Arithmetic can produce nonfinite values. Check with `Number.isFinite` before SVG insertion.

| Call | Result |
| --- | --- |
| `Math.random()` | Next compile-time pseudorandom value in [0,1). Arguments evaluate without setting a seed. See [section 5.4](#54-random-sequences). |
| `sampleRate` | Read-only global Number giving the audio sampling rate in Hz, default 48000, alternatively 44100 |
| `Math.abs(x)` | Absolute value |
| `Math.sign(x)` | 1 for positive values, −1 for negative values. Preserves signed zeros and `NaN`. |
| `Math.imul(x,y)` | Convert to 32-bit integers and return the low 32 bits of the product as a signed integer. |
| `Math.min(...xs)`, `Math.max(...xs)` | Minimum or maximum over all arguments. With none, including an empty spread, return positive or negative infinity respectively. |
| `Math.floor(x)`, `Math.ceil(x)`, `Math.trunc(x)` | Round down, up or toward zero |
| `Math.round(x)` | Nearest integer, ties toward positive infinity. `Math.round(-1.5)` gives `-1`. |
| `Math.sqrt(x)`, `Math.cbrt(x)`, `Math.pow(x,y)` | Square root, real cube root or power |
| `Math.hypot(...xs)` | Square root of the sum of squares. `Math.hypot(x2-x1,y2-y1)` gives the distance between points. |
| `Math.log(x)`, `Math.log2(x)`, `Math.log10(x)` | Logarithms to bases e, 2 and 10. Zero gives `-Infinity` and negative numbers give `NaN`. |
| `Math.exp(x)` | Base-e exponential |
| `Math.sinh(x)`, `Math.cosh(x)`, `Math.tanh(x)` | Hyperbolic sine, cosine and tangent |
| `Math.sin(x)`, `Math.cos(x)`, `Math.tan(x)` | Sine, cosine and tangent |
| `Math.asin(x)`, `Math.acos(x)`, `Math.atan(x)`, `Math.atan2(y,x)` | Inverse trigonometric functions and quadrant-aware angle |
| `Number([value])`, `String([value])` | Numeric or string conversion, defaulting to `0` or `""` with no argument |
| `Number.isFinite(value)` | True only for a finite number |
| `Number.isInteger(value)` | True only for a finite integer, without coercing strings or booleans |
| `parseInt(s[,radix])`, `Number.parseInt(s[,radix])` | Leading integer in radix 2–36. An omitted radix or 0 selects decimal unless `0x` selects hexadecimal. |
| `parseFloat(s)`, `Number.parseFloat(s)` | Leading decimal number, including an optional exponent. `parseFloat("3.5px")` gives `3.5`. |
| `x.toFixed([digits])` | Fixed-decimal string with 0–100 fractional digits, default 0 |
| `x.toString()`, `x.toString(radix)` | String in radix 2–36, default decimal. Digits 10–35 use lowercase `a`–`z`. |

`(255).toString(16)` gives `"ff"` and `(-10.625).toString(2)` gives `"-1010.101"`. Omitting the radix or passing `undefined` selects decimal. Other arguments convert to numbers and truncate toward zero. Nonfinite results or values outside 2–36 raise `E_TYPE`. Parentheses separate an integer literal from the member access dot.

`parseInt` and `parseFloat` skip leading whitespace and stop at an invalid suffix, returning `NaN` without a valid prefix. `Number("3px")` gives `NaN` because the entire string must represent a number.

### 7.2 Strings

| Call | Result |
| --- | --- |
| `s.slice([start[,end]])` | Substring from `start` up to but excluding `end`. A negative index counts from the end. |
| `s.padStart(n[,pad])`, `s.padEnd(n[,pad])` | Repeat padding on the left or right to length `n`. The default pad is a space. Empty padding or sufficient length returns the original. |
| `s.trim()` | Remove leading and trailing JavaScript whitespace and line terminators. |
| `s.repeat(count)` | Repeat the string. A count that is negative after truncation toward zero or infinite raises `E_TYPE`. |
| `s.startsWith(search[,start])`, `s.includes(search[,start])` | Boolean prefix match at `start` or search at or after `start`, default 0 |
| `s.endsWith(search[,end])` | Test whether the prefix ending at `end` ends with the search string. Default to the entire string. All three methods clamp positions to the range from 0 to string length. |
| `s.split([sep[,limit]])` | Split on a literal separator. Omission gives a one-item array with the original string. An empty separator splits code units. `limit` converts to unsigned 32-bit and caps item count. Zero gives an empty array. |
| `s.replace(search,replacement)` | Replace the first literal match with a string or the result of `(match,index,source)=>text`. No match returns the original. |
| `s.replaceAll(search,replacement)` | Replace all nonoverlapping literal matches in the original, left to right, using the same rules as `replace`. Empty search matches every code unit boundary including both ends. |

In replacement strings `$$` inserts a dollar sign, `$&` the match, <code>$&#96;</code> the preceding text and `$'` the following text. Callback results are inserted literally.

```vela
!vela 0.5;
const xs=[4,255,128];
const hex=x=>x.toString(16).padStart(2,"0");
const fill="#"+xs.map(hex).join("");
svg "0 0 100 100" {
  circle 50 50 $(Math.max(...xs)/6) fill=$fill;
}
```

The circle has radius `42.5` and fill `#04ff80`. `padStart` adds a leading zero to channels below 16.

### 7.3 Creating, reading and modifying arrays

Only methods marked in-place modify the source array themselves. New arrays retain references to contained objects.

| Call | Behavior and result |
| --- | --- |
| `Array.from(source[,fn])` | Consume an iterable or read an array-like object by `length` and numeric keys, using `undefined` for missing items. Optionally map with `fn(value,index)`. Nullish sources raise an error. |
| `Array.isArray(x)` | True only for arrays. Array-like objects and iterators return false. |
| `xs.at([index])` | First item by default. Negative indices count from the end. Out-of-bounds indices yield `undefined`. |
| `xs.includes(x[,fromIndex])` | Boolean SameValueZero search from the given index, default 0. Negative indices count from the end and clamp at 0. A start at or beyond length returns `false`. |
| `xs.slice([start[,end]])` | Shallow copy of the slice or, by default, the whole array |
| `xs.concat(...items)` | Shallow copy followed by each array argument’s items in order. Other arguments append as single items. |
| `xs.flat([depth])` | Flatten nested arrays in order to the given depth. Omitted or `undefined` means one level. Nonpositive depth gives a shallow copy. `Infinity` flattens all levels. Cycles raise `E_BUDGET`. |
| `xs.join([sep])` | Join as a string, by default with commas. `null` and `undefined` become empty strings. |
| `xs.push(...items)` | Append in place and return the new length. |
| `xs.pop()`, `xs.shift()` | Remove and return the last or first item in place. Empty arrays yield `undefined`. |
| `xs.unshift(...items)` | Prepend in place in argument order and return the new length. |
| `xs.fill(value[,start[,end]])` | Fill the slice in place with one value and return the original array. An object is shared by all filled items. |
| `xs.splice([start[,deleteCount[,...items]]])` | Delete and insert in place at `start` and return an array of removed items. No arguments leave the array unchanged. A sole `start` deletes to the end. An explicit `undefined` or negative delete count means zero. |
| `xs.reverse()` | Reverse in place and return the original array. |
| `xs.sort([compare])` | Stable in-place sort returning the array. Defaults to UTF-16 string order with `undefined` last. A comparator `(a,b)` returns negative, zero or positive for before, equal or after. `NaN` counts as zero. Use `(a,b)=>a-b` for ascending numbers. |
| `xs.toReversed()`, `xs.toSorted([compare])` | A reversed or stably sorted copy using `reverse` or `sort` rules. The original order stays intact. |

To join two boundaries without changing point order in the source, reverse a copy of the lower boundary.

```vela
!vela 0.5;
const upper=[[4,18],[32,4],[60,12]];
const lower=[[4,28],[32,14],[60,22]];
const boundary=upper.concat(lower.toReversed());
svg "0 0 64 32" {
  polygon $(boundary.map(p=>p.join(",")).join(" ")) fill=#197b92;
}
```

### 7.4 Array callbacks

`fn` receives `(value,index,array)`. A `reducer` also receives the accumulator as its first argument. Iteration captures length at the start and reads values as it reaches their indices. Items beyond the initial length are ignored. Removed indices are usually skipped. `find` and `findIndex` visit them with `undefined`. `map` fails if a missing index would create a hole.

| Call | Behavior and result |
| --- | --- |
| `xs.map(fn)` | New array of callback results in order |
| `xs.flatMap(fn)` | Append each result immediately to a new array, flattening arrays one level. Return `[]` to skip an item. |
| `xs.filter(fn)` | New array of original items whose callbacks returned truthy values |
| `xs.reduce(reducer[,init])` | Accumulate from left to right and return the final value. Without an initial value, start with the first item and call from the second. Empty input then fails. Explicit `undefined` counts as an initial value. |
| `xs.forEach(fn)` | Call in order, discard results and return `undefined`. |
| `xs.find(fn)` | Stop at the first truthy result and return the item passed to that call, or `undefined` if none. |
| `xs.findIndex(fn)` | Stop at the first truthy result and return its index, or `-1` if none. |
| `xs.some(fn)` | Stop at the first truthy result with `true`. Empty inputs or all falsy results give `false`. |
| `xs.every(fn)` | Stop at the first falsy result with `false`. Empty inputs or all truthy results give `true`. |

### 7.5 Objects and attribute sets

| Call | Result |
| --- | --- |
| `Object.keys(o)` | Array of own enumerable keys in the order from section 4 |
| `Object.values(o)` | Corresponding values |
| `Object.entries(o)` | Corresponding `[key,value]` pairs |
| `Object.fromEntries(pairs)` | Plain object from iterable pairs. Keys convert to strings. Later entries overwrite earlier ones. |
| `Object.groupBy(items,fn)` | Group iterable items by the string form of `fn(item,index)`. Each field in the resulting object holds an array of original items. |

The first three methods reject nullish inputs. `Object.fromEntries` and `new Map` accept arrays or plain objects as individual pairs. They read fields `0` and `1`, defaulting missing fields to `undefined`. Primitive values such as strings cannot serve as pairs. A Map can be passed directly to `Object.fromEntries`.

This example filters out unset attributes and generates circles in grid order. The index from `entries()` determines the radius.

```vela
!vela 0.5;
const key="stroke-width";
const options={fill:"navy",stroke:undefined,[key]:2};
const attrs=Object.fromEntries(
  Object.entries(options).filter(([,v])=>v!==undefined)
);
const points=[10,30,50].flatMap(x=>[10,30].map(y=>[x,y]));
svg "0 0 60 40" {
  for (const [i,[x,y]] of points.entries()) {
    circle $x $y $(3+i) ...attrs;
  }
}
```

### 7.6 Map, Set and iterators

Here `c` is a Map or Set, `m` a Map, `s` a Set and `a` an array. See section 4 for traversal order and visibility of changes.

| Form | Behavior and result |
| --- | --- |
| `new Map([pairs])`, `new Set([values])` | Create a collection from an iterable. Omitted or nullish input creates an empty collection. |
| `Map.groupBy(items,fn)` | Collect original items in iteration order as with `Object.groupBy`, using callback results directly as Map keys compared by SameValueZero. |
| `m.get(k)`, `m.set(k,v)` | Read a value or `undefined` if absent. Inserting or updating returns the Map. |
| `s.add(v)` | Add a value and return the Set. |
| `c.size`, `c.has(k)` | Entry count or membership of a key or value |
| `c.delete(k)`, `c.clear()` | Delete one item and return success, or clear the collection and return `undefined`. |
| `c.forEach(fn)` | Call `fn(value,key,c)` in order and return `undefined`. Set keys equal their values. |
| `a.keys()`, `a.values()`, `a.entries()` | Iterator of numeric indices, values or `[index,value]` pairs |
| `c.keys()`, `c.values()`, `c.entries()` | Iterator of keys, values or `[key,value]` pairs. Set `entries()` yields `[value,value]`. |
| `iterator.next()` | Consume an item and return `{value,done:false}`, then `{value:undefined,done:true}` after exhaustion. |

```vela
!vela 0.5;
const colors=new Map(Object.entries({sea:"#197b92",sun:"#ffb247"}));
const bands=new Set(["sea","sun","sea"]);
svg "0 0 120 40" {
  let x=0;
  for (const band of bands) {
    rect $x 0 60 40 fill=$(colors.get(band)??"gray");
    x+=60;
  }
}
```

### 7.7 JSON

`JSON.parse(text[,reviver])` uses strict JSON grammar and binary64 numbers. The last duplicate key wins. Optional `reviver(key,value)` transforms children before parents. The root key is `""` and array indices are strings. Returning `undefined` removes an object field. Removing an array item would create a hole and raises `E_UNSUPPORTED`. Section 4 restrictions apply to `__proto__`. Invalid JSON raises `E_TYPE`.

`JSON.stringify(value[,replacer[,space]])` emits JSON in object enumeration order. A callable `toJSON(key)` runs before replacement. `replacer` may be a `(key,value)=>result` callback or an array of strings and numbers selecting and ordering object fields. `space` specifies a space count or indentation string up to 10 UTF-16 code units. Callbacks follow compile-time function rules without `this` or extra parsing context.

- Nonfinite numbers become `null`. Functions and `undefined` are omitted in objects, become `null` in arrays and return `undefined` at the root.
- Map and Set entries are not enumerable. To preserve them, convert to an array first, as in `JSON.stringify([...palette])`.
- Cycles raise `E_TYPE`. Compilation budgets bound nesting, output length and work.

### 7.8 Matrices and coordinate systems

Specify 2D transforms as SVG strings or six-element arrays and 3D transforms as strings from section 9.3 or 16-element arrays. To compose, invert or transform coordinates, pass the same array to `matrix(array)`. The immutable matrix copies the numbers at construction and ignores later array changes.

- `matrix([a,b,c,d,e,f])` defines a 2D 3×3 matrix with rows `[a,c,e]`, `[b,d,f]` and `[0,0,1]` in SVG `matrix(a b c d e f)` order.
- Sixteen numbers form a 3D 4×4 matrix in column-major CSS `matrix3d(...)` order. Translation occupies indices 12, 13 and 14.

| Expression | Result |
| --- | --- |
| `A*B` | Product of matrices of equal dimensions. For column vectors apply B, then A. |
| `M*[x,y]`, `M*[x,y,z]` | Transform a 2D or 3D point into a new array of the same length. Append `w=1` and divide by transformed w. Zero w raises an error. |
| `M*[x,y,w]`, `M*[x,y,z,w]` | Explicit homogeneous coordinates return the full vector without division. For affine transforms `w=0` represents a direction unaffected by translation. |
| `M.T()` | Full transpose, retaining the last row |
| `M.inverse()` | Inverse or an error for singular matrices |

Inputs and results must be finite. Matrix operations return new values. When used as transforms or samples, 2D matrices require a final row of `[0,0,1]` and 3D matrices must meet the invertible affine conditions of section 9.3. A transposed translation matrix can be used in further calculations but cannot act directly as an affine transform.

This example rotates local geometry 90° then translates it to `(40,20)`. The center of the circle coincides with the line endpoint.

```vela
!vela 0.5;
const move=matrix([1,0,0,1,40,20]);
const turn=matrix([0,1,-1,0,0,0]);
const pose=move*turn;
const [x,y]=pose*[12,0];
svg "0 0 80 48" {
  line 0 0 12 0 transform=$pose stroke=navy;
  circle $x $y 3 fill=teal;
}
```

Inside the canvas, `getLocalMatrix()` returns the current element’s transform or identity. `getCTM()` returns the cumulative transform from that element into canvas or 3D world coordinates. During header evaluation both query the parent. The element itself participates after entering its child block. Macros query the hierarchy at the call site.

- 2D queries compose SVG `transform` attributes only, excluding CSS, viewport layout, explicit animation children and screen coordinates. 2D texture content has an independent coordinate system.
- 3D queries include transforms in the current space. Project a local point with `camera.project(getCTM()*[1,2,3])`.
- Ordinary statements and audio callbacks query the first frame. Visual sampling queries the current frame and distinguishes repeated times on a shared clock by index. For a 2D child with a different schedule, parent components interpolate at normalized time, taking the last entry at a repeated time. Queries never rerun parent functions.

### 7.9 Path length and sampling by distance

`new Path2D(d)` accepts SVG path strings with `M L H V C S Q T A Z`, their relative forms and implicit repeated commands. Construction captures geometry. Subsequent queries share an arc-length index. These two compile-time extensions to Path2D follow SVG geometry query semantics.

- `p.getTotalLength()` returns total local length, including closing edges and excluding moves. Curves use numerical integration. `pathLength`, stroke and external transforms have no effect.
- `p.getPointAtLength(s)` returns `{x,y}` at distance s along the path. Finite distances clamp to [0,total length]. Zero selects the first move point. A positive distance exactly on a subpath boundary selects the preceding endpoint. Empty paths have length zero and reject point queries.

The dots below are equally spaced by arc length. A rectangle moves along the same path.

```vela
!vela 0.5;
const d="M10 60 C50 -10 110 110 150 40";
const curve=new Path2D(d), length=curve.getTotalLength();
function pose(t) {
  const {x,y}=curve.getPointAtLength(t*length);
  return [1,0,0,1,x,y];
}
svg $([0,0,160,100]) {
  path $d fill=none stroke=teal stroke-dasharray=$([4,2]);
  for(let i=0;i<=10;i++) {
    circle 0 0 2 fill=teal transform=$(pose(i/10));
  }
  !timeline dur=3s repeatCount=indefinite {
    rect -4 -4 8 8 fill=coral transform=$pose;
  }
}
```

## 8 JavaScript compatibility

The preceding sections define the syntax and built-ins available at compile time. The table lists common differences from JavaScript. Literal scripts embedded in SVG still run in the browser's JavaScript environment.

| JavaScript feature | Compile-time behavior and alternatives in VELA |
| --- | --- |
| `var`, automatic semicolon insertion | Use `let`, `const` and explicit semicolons, as in `const x=10,y=20;`. |
| Branches or loops without braces, `for...in` | Use blocks. Iterate over objects with `for (const [k,v] of Object.entries(o)) { … }`. |
| `==`, `!=`, `instanceof` | Use `===`, `!==`, `Array.isArray`, `Number.isFinite` and related operations. Read optional settings with expressions such as `theme?.stroke?.width??2`. |
| BigInt, sparse arrays, `delete` operator | Section 4 defines numbers and arrays. Collections support `delete(k)`. |
| Classes, `this`, accessors, prototypes, custom constructors | Use plain objects and closures. Only direct construction of the built-in Map, Set and Path2D types supports `new`. |
| `Symbol.iterator`, generators, custom iteration protocols | Only the built-in iterables and iterators in section 4 work. A plain object with a `next` field is not iterable. |
| `thisArg`, macros as callbacks | Pass data through arguments or closures. To emit nodes, call a macro from a `for...of` loop in a visual block. |
| Regular expressions | `split`, `replace` and `replaceAll` match literal strings. |
| `try/catch`, `throw`, `async/await` | No equivalent syntax. The caller handles compiler diagnostics. |
| `Date`, `eval`, the DOM, file and network APIs | No corresponding objects or methods at compile time. |

## 9 3D space

Use `!space3d` to draw 3D primitives. Import the [3D modeling library](#99-3d-modeling-library) to generate solids, extrude profiles, sample surfaces or project points with a separate camera.

### 9.1 Scope and inheritance

`!space3d { … }` emits a sequence of standard SVG nodes as children of the root `svg`. The block runs compile-time statements, loops and macros to collect world coordinates, faces and styles. Visibility is resolved for the entire block when it ends. Primitives occlude one another within a block. Separate blocks and any 2D nodes between them stack in source expansion order, with no shared visibility calculation. Spaces cannot nest. Ordinary SVG elements keep the signatures from section 2.

```vela
!vela 0.5;
svg "0 0 400 180" {
  !space3d {
    !camera 0 0 8 0 0 0 up="0 1 0" near=0.1 far=100;
    !intrinsic 160 160 100 90;
    line -2 0 0 2 0 0 stroke=teal stroke-width=3;
    line -2 1 2 2 1 2 stroke=coral stroke-width=3;
  }
  line 200 10 200 170 stroke=silver;
  !space3d {
    !intrinsic ortho 20 20 300 90;
    line -2 0 0 2 0 0 stroke=teal stroke-width=3;
    line -2 1 2 2 1 2 stroke=coral stroke-width=3;
  }
  !space3d {
    text 0 -2 0 text-anchor=middle {|Orthographic|}
  }
}
```

- `!camera` and `!intrinsic` are optional. Each uses the current block's declaration, otherwise the preceding block's settings, falling back to defaults on first use. The directives may appear in either order.
- Omitting a directive inherits its settings. In an explicit declaration, omitted fields take system defaults. Empty `!camera;` and `!intrinsic;` directives restore the default camera and perspective intrinsics respectively.
- Inheritance follows execution order within a document, including macro calls and loop iterations. Unexecuted branches have no effect. Compilations do not read settings from other documents.
- `!light` and `!orbit` apply only to the current block. Each configuration directive may execute at most once per block and must precede the first primitive or 3D `g`. These directives emit no XML.
- Computation inside the block follows sections 4 through 7. Fields for spatial geometry also accept arrays. Each primitive captures its local coordinates, indices, style and transform trajectory when collected. Later array mutations have no effect on collected geometry.

#### Block header settings

`!space3d` accepts named attributes and attribute spreads directly. Camera, intrinsics, lighting and orbit each form a group. Declare each group once at most, either in the header or inside the block. Different groups can use different locations. The header accepts no positional arguments.

| Header fields | Equivalent directive in the block |
| --- | --- |
| `eye target up near far` | The corresponding fields of `!camera` |
| `mode fx fy cx cy` | The corresponding fields of `!intrinsic` |
| `light ambient` | `!light direction=… ambient=…` with `light` pointing from the surface toward the light source |
| `lights` | `!light lights=…;` with the light array in section 9.4. Mutually exclusive with `light` and `ambient`. |
| `orbit dur samples keyTimes repeatCount` | `!orbit angle=…` and its timing fields. `orbit` specifies the angle, which is zero when only timing fields are present. |

Each header expression evaluates once in the enclosing scope, in written order. The compiler then applies orbit, camera, intrinsics and lighting in that order, so sampling times are known before it calls dynamic fields. Within a group, callbacks run in field order. Undeclared groups follow the same inheritance and default rules. Empty directives inside the block can still reset inherited camera settings or intrinsics.

```vela
!vela 0.5;
import {box} from "std:3d";
const view={eye:[4,3,9],target:[0,0,0]};
svg "0 0 320 240" {
  !space3d ...view light="-3 6 4" orbit=360 dur=8s {
    mesh ...(box(3,2,1)) fill=#328bc1;
  }
}
```

### 9.2 Coordinates, extrinsics and intrinsics

World coordinates are right-handed with Y pointing up. Spatial values must be finite numbers with absolute value at most `1e24`. Lengths are unitless. Numeric and vector arguments accept `$name` or `$(expr)`. Vectors accept arrays or strings with whitespace or commas between components.

The default camera sits at `(0,0,10)`, looks at the origin and has a vertical field of view of 60°. For a root `viewBox` of `x y W H`, the default principal point is `(x + W/2, y + H/2)` and the default perspective focal lengths are `fx = fy = H / (2 tan 30°)`. Without a `viewBox`, the origin is `(0,0)` and width and height come from unitless or px dimensions. Missing dimensions default independently to 300 and 150 for computing intrinsics. Inferred dimensions neither appear in the SVG nor add clipping boundaries.

```vela
!vela 0.5;
svg "0 0 400 300" {
  !space3d {
    mesh $([[-2,-1,0],[2,-1,0],[0,2,0],[0,0,2]]) $([[0,1,3],[1,2,3],[2,0,3],[0,2,1]])
      fill=#197b92 stroke=white;
  }
}
```

Configuration directives follow the argument order and duplicate checks in section 2. `!camera 4 3 ez=8;` uses the default target. `!intrinsic ortho 20 cy=90 fy=20;` uses the default horizontal principal point coordinate. Named fields alone also work, as in `!camera ez=6 near=0.1;` and `!intrinsic cx=100;`. Supply all three direction components for a directional light, as in `!light 1 z=2 y=3;`.

| Directive | Meaning |
| --- | --- |
| `!camera ex ey ez tx ty tz;` | Camera position E and target T. Defaults are `up="0 1 0"`, `near=0.01` and `far=1e9`. E and T must differ. The up vector must be nonzero and nonparallel to the viewing direction. Require `1e-15 ≤ near < far`. |
| `!intrinsic fx fy cx cy;` | Pinhole perspective. `fx fy` are positive focal lengths and `cx cy` is the principal point, all in root canvas user units. An explicit `perspective` may precede the arguments. |
| `!intrinsic ortho fx fy cx cy;` | Orthographic projection. Positive `fx fy` give horizontal and vertical canvas units per world unit. `!intrinsic ortho;` uses the default perspective focal length divided by 10, matching the scale at Z=0 with the default camera. The named attribute `mode=ortho` also works. |
| `!light x y z ambient=0.25;` | Nonzero world direction from the surface toward the light. The ambient fraction ranges from 0 to 1. |
| `!orbit 360 dur=8s samples=48 repeatCount=indefinite;` | The camera orbits the up axis through T. Angles follow the right-hand rule. The example shows the defaults. |

Let `F = normalize(T − E)`, `R = normalize(F × up)` and `U = R × F`. For world point P, take the dot products of `P − E` with R, U and F to get X, Y and D. Forward depth D is positive. Set `k = 1/D` for perspective or `k = 1` for orthographic projection. The image coordinates are `u = cx + fx·X·k` and `v = cy − fy·Y·k`. The vertical flip matches SVG coordinates.

Lines and faces are clipped in camera coordinates before perspective division. Clipping includes the near and far planes and the four sides of the root `viewBox`. Without a `viewBox`, explicit numeric or px dimensions provide bounds. If neither is available, only the near and far planes apply. Output coordinates have at most six decimal places. Segments of zero projected length and faces of zero projected area are discarded.

### 9.3 Geometry, transforms and styles

3D primitives can mix positional arguments, named attributes and attribute spreads. All positional fields listed below are required. For example, `line 0 0 0 z2=1 y2=2 x2=3;` and `mesh $V faces=$F;` supply all required fields.

| Primitive | Positional fields | Meaning |
| --- | --- | --- |
| `line` | `x1 y1 z1 x2 y2 z2` | Two endpoints |
| `polyline`, `polygon` | `points` | Array of XYZ triples, flat sequence of numbers or coordinate string. Polylines may be nonplanar. Polygons close automatically. |
| `mesh` | `vertices faces` | XYZ points and an array of faces with zero-based indices. See section 9.4. With `uv`, a child block contains 2D SVG as described in section 9.8. |
| `rect` | `x y z width height` | Rectangle in the local XY plane extending along positive X and Y. Width and height must be positive. |
| `plane` | `x y z width height` | Opaque rectangle with the same geometry as `rect`. Its child block contains 2D SVG. See section 9.7. |
| `circle`, `ellipse` | `cx cy cz r`, `cx cy cz rx ry` | Circle or ellipse in the local XY plane with positive radii. Analytic projection takes precedence by default. An explicit integer `segments` from 3 to 4096 gives a polygon with vertices at equal angular intervals. |
| `point` | `x y z` | Marker centered on the projected point. `r` is a positive canvas radius and defaults to 2. |
| `text` | `x y z` | Screen-facing label with font size in canvas units. Use a raw text block or an ordinary block with computation and `!text`. |
| `g` | None | Groups transforms and inherited styles. Requires a child block and cannot have an `id`. |

Groups and primitives accept transforms such as `transform="translate(1 2 0) rotateY(35) scale(2)"`. Supported operations are `translate(x y z)`, `rotateX(deg)`, `rotateY(deg)`, `rotateZ(deg)` and nonzero `scale(s)` or `scale(sx sy sz)`. Angles are in degrees. Transforms apply from right to left, with child transforms before parent transforms. The projected output omits the 3D transform string.

A 3D `transform` also accepts a column-major array of 16 numbers, a 3D matrix object or `matrix3d(...)` in a transform list. The matrix must be invertible with last row `0 0 0 1`. The camera and intrinsics determine perspective. 3D transforms may include shear and reflection.

A 3D `g` passes styles to children field by field during collection. Children can override them. Supported fields are `fill`, `stroke`, `stroke-width`, `stroke-linejoin`, `stroke-linecap`, `stroke-miterlimit`, `stroke-dasharray`, `stroke-dashoffset`, `stroke-opacity`, `opacity`, `color`, `class`, `vector-effect`, `font-size`, `font-family`, `font-weight`, `font-style`, `text-anchor`, `dominant-baseline` and `letter-spacing`. Lines and polylines default to `stroke=currentColor`. Widths and dashes are measured in the image plane. An `id` appears once on the primitive's main output group. When a primitive emits both faces and strokes, the main group holds the fill paths and strokes appear separately. Within a space, `plane` and `mesh` with `uv` can contain ordinary SVG in their child blocks.

#### Projecting circles and ellipses

Both orthographic and perspective projections support analytic ellipses. Projection uses the transformed center and both semiaxes, accounting for perspective shifts on tilted planes. Complete static outlines can emit SVG `circle` or `ellipse` elements directly. Shapes that reference paint servers such as gradients use elliptical arc commands `A` in a path to preserve paint coordinates.

Stroke-only circles and ellipses can intersect the view frustum, occluding faces and depth intersection lines. The compiler emits elliptical arcs over visible angular intervals. Each visible outline starts a new subpath. Clipping lines and occlusion boundaries receive no stroke.

The following cases fall back to a 64-segment polygon.

- The projection degenerates, crosses the camera plane, becomes numerically unstable or has a semiminor axis that rounds to zero at output precision.
- A filled face needs clipping or its projected bounding box intersects another primitive in the same space. Drawing and visibility use the same vertices.
- Dashes, a primitive's `class` or a root `svg` with `class` or `style` require the original polyline start and styling.

### 9.4 Mesh visibility and lighting

```vela
!vela 0.5;
const V=[[-1,-1,0],[1,-1,0],[0,1,0],[0,0,2]];
const F=[[0,2,1],[0,1,3],[1,2,3],[2,0,3]];
svg "0 0 300 240" {
  !space3d {
    !camera 4 3 6 0 0 0;
    !intrinsic 360 360 150 120;
    !light 1 3 2 ambient=.35;
    !orbit 360 dur=8s samples=96;
    mesh vertices=$V faces=$F fill=#44bbae stroke=#164052;
  }
}
```

Each face needs at least three distinct valid integer indices. Do not repeat the first index at the end. Occluding faces must be planar convex polygons. A mesh may be concave, open, perforated or intersect other meshes. Triangulate individual concave faces and nonplanar quads first.

By default strokes cover every face edge, including triangulation diagonals. Use `edges` to select edges explicitly. Each pair must connect adjacent vertices of a face in `faces`, including the last and first vertices. An undirected edge with shared indices is drawn once. `edges` has no effect on faces or occlusion. For example, `mesh $V $([[0,1,2],[0,2,3]]) edges=$([[0,1],[1,2],[2,3],[3,0]]) stroke=navy;` strokes only the perimeter, omitting diagonal `[0,2]`.

| `mesh` mode | Visible result |
| --- | --- |
| `mode=solid` (default) | Draws visible fills and explicit strokes. Untextured faces default to black. `fill=none` preserves occlusion and renders a wireframe with hidden lines removed. |
| `mode=hidden` | Suppresses fills while preserving occlusion. Draws visible edges only by default, with `stroke=currentColor`. |
| `mode=wireframe` | Ignores this mesh's faces and draws only its edges. Other occluders in the same block may still hide edges. |

With `fill=none`, `rect`, `polygon`, `circle` and `ellipse` draw outlines only and do not occlude other primitives. Occluding faces are double-sided and opaque. Translucent blending is unsupported. Stylesheets, gradient opacity and later scripts have no effect on compile-time depth. A single directional `!light` requires a `#rgb` or `#rrggbb` base color. Vertex winding after transformation determines the unit normal N. Normalize the light direction to L, multiply each RGB component by `ambient + (1 − ambient)·max(0, N·L)` and round. Reversing the winding changes brightness without culling the face.

Visibility is resolved per segment and face over regions of projected overlap. Perspective uses `1/D` and orthographic projection uses `−D`. Larger values are closer to the viewer. Both interpolate linearly in the image plane. Intersections split geometry and hidden fragments are removed. Later faces win coplanar overlaps. Auxiliary edges from splitting receive no stroke. Fills of the same color on one primitive may merge along shared edges. Each texture triangle keeps its own mapping. Drawing proceeds from fills and shadows to hidden lines, visible lines, then markers and text with visible anchors. Line visibility uses centerlines. The anchor determines visibility for an entire marker or label. Separate spaces composite in 2D drawing order.

#### Contours and hidden lines

`contours`, `creaseAngle` and `hiddenStyle` apply only to `solid` and `hidden` meshes. These features, along with `lights`, materials and planar shadows below, require the [C++ 3D renderer](native-3d.md#installation-and-verification). No standard library import is needed.

`contours` selects the union of the following categories among stroke candidates. Supply a nonempty whitespace-separated string such as `contours="silhouette crease"` or an array of strings. Omitting it keeps all candidate edges. A textured mesh may duplicate vertices on opposite sides of a seam. Classification treats vertices at exactly the same position as one point while keeping their texture coordinates independent.

| Category | Selected edges |
| --- | --- |
| `border` | Open boundaries belonging to a single face |
| `silhouette` | Open boundaries and view-dependent silhouettes where adjacent faces project to the same side of the edge |
| `crease` | Edges where the angle between adjacent faces reaches `creaseAngle`. Flat coplanar edges are excluded. The threshold defaults to 30°, accepts 0° through 180° and requires `crease`. |
| `material` | Edges where adjacent faces have different `groups` indices. Lighting differences do not create material boundaries. |

Set `hiddenStyle` to also draw the occluded portions of candidate edges, as in `hiddenStyle=$({stroke:"#678","stroke-dasharray":[3,2],"stroke-opacity":.4})`. Its fields override the original stroke style. Supported fields are `stroke`, `stroke-width`, `stroke-dasharray`, `stroke-dashoffset`, `stroke-opacity`, `stroke-linecap`, `stroke-linejoin`, `opacity`, `class`, `color` and `vector-effect`. With contours or hidden lines enabled, an unspecified `stroke` defaults to `currentColor`.

#### Lights, materials and shadows

`lights` accepts an array of light objects or a function that returns the entire array for each frame. Each object requires `type` and may specify `color` (default `"#fff"`) and nonnegative `intensity` (default 1). Light and material colors use `#rgb` or `#rrggbb`.

| `type` | Fields and effect |
| --- | --- |
| `"ambient"` | Illuminates faces uniformly in all orientations. |
| `"directional"` | `direction` is a nonzero world vector pointing toward the light. |
| `"point"` | `position` gives world coordinates. At distance d, intensity scales by `max(1,d)` raised to `−decay`. `decay` is nonnegative and defaults to 0. A light at the face center is skipped. |

A filled face can specify `material` as a color string or an object. `fill` defaults to the primitive's base color. `specular` gives a highlight color or a white highlight intensity from 0 to 1, defaulting to 0. `shininess` is a positive specular exponent, defaulting to 32. `emissive` gives the emission color and defaults to black.

Each face is shaded using its transformed normal. The face center is the mean of its vertices or the center of an analytic circle or ellipse. Ambient, diffuse and specular contributions accumulate per RGB component across lights. Lit faces facing the camera use the half vector H, the normalized sum of the unit vectors toward the light and the camera. The specular factor is `max(0,N·H)` raised to `shininess`. Emission is added last and the result clamped to 0 through 255. Omitting lights retains the base color plus emission. Explicit `lights=$([])` leaves only emission.

A `mesh` can supply a nonempty `materials` array in place of `material`. A single material applies to every face. With multiple materials, `groups` selects a material per face. Without `groups`, supply one material per face in face order. The `groups` array must have the same length as `faces`. Each entry is a zero-based nonnegative safe integer (at most 2⁵³−1) and must be in range when selecting among multiple materials. Triangles created by texture subdivision inherit the original face's group.

`castShadow` and `receiveShadow` are booleans that default to `false`. With `castShadow=true`, occluding faces cast shadows. A receiver with `receiveShadow=true` must be a filled `rect`, `polygon`, `plane` or a single-face untextured `solid` mesh. If there are receivers, each sample time needs a directional or point light. Primitives do not cast shadows on themselves. Shadows on the same receiver are combined, clipped to its visible region and painted once in black at 0.25 opacity.

```vela
!vela 0.5;
import {box,join,transform} from "std:3d";
const block=box(1.5,2,1);
const shift=[1,0,0,0, 0,1,0,0, 0,0,1,0, 2,0,0,1];
const pair=join([block,transform(block,shift)]);
svg "0 0 320 200" {
  !space3d eye="4 3 8" target="1 0 0"
    lights=$([{type:"ambient",intensity:.3},{type:"directional",direction:[2,3,4]}]) {
    rect -4 -3 -1 10 6 fill=#eff3fa receiveShadow=true;
    mesh ...pair materials=$(["#258ba0",{fill:"#d58b34",specular:.5}])
      contours="silhouette crease" stroke=#263447 castShadow=true;
  }
}
```

#### Simplifying visible paths

3D polygons allow consecutive duplicate coordinates and a repeated closing point. At least three vertices must remain after deduplication. Indexed meshes still require distinct indices within each face.

After clipping and visibility resolution, the compiler removes consecutive duplicate points and collinear points lying between their neighbors on the same visible path. It keeps reversals and endpoints of visible intervals. Closed fill contours also check for collinearity across the closing edge. Ordinary 2D SVG paths are unaffected.

Within one mesh, visible edges can join only at shared original vertex indices. Endpoints created by clipping and occlusion cannot join. By default, solid strokes merge only along consecutive collinear edges. With `stroke-linecap=round` and `stroke-linejoin` omitted or set to `round`, corners may join with round joins. Dashed strokes, primitives with a class and scenes with `class` or `style` on the root `svg` keep individual mesh edges.

#### Visible regions and clipId

Set `clipId` on a filled `rect`, `polygon`, `circle`, `ellipse`, `plane` or `mode=solid` mesh to export the primitive's visible region as an SVG `clipPath` after occlusion. The primitive still draws normally. The value is a nonempty ID without whitespace or a leading `#` and follows the document-wide reference rules in section 3.2.

The clip region updates in root canvas coordinates as the primitive and occluders move. It combines visible face fills, preserves holes and ignores strokes, opacity and texture content. A fully occluded primitive has an empty region. Applying `clip-path="url(#...)"` to 2D content preserves that content's own coordinates. For patterns that follow a curved surface, see [mesh textures](#98-mesh-textures).

Here the post moves horizontally and the white line moves vertically. They share the same sampling times. With `clipId=panel`, the white line appears only on the visible blue area clear of the post.

```vela
!vela 0.5;
svg "0 0 240 120" {
  !timeline dur=4s keyTimes=$([0,.2,.5,.8,1]) repeatCount=indefinite {
    !space3d {
      !intrinsic ortho 48 48;
      rect -2 -1 0 4 2 fill=#197b92 clipId=panel;
      rect -.2 -1.25 1 .4 2.5 fill=#24364a
        transform=$(t=>"translate("+2*Math.cos(2*Math.PI*t)+" 0 0)");
    }
    rect 0 58 240 4 clip-path="url(#panel)" fill=white {
      animate y values=$(t=>58+24*Math.sin(2*Math.PI*t));
    }
  }
}
```

### 9.5 Timelines and 3D motion

`!timeline` can synchronize 2D animation with a 3D scene. The sign below swings with its support. A red post occludes part of the sign according to depth. The circle on the sign moves along the 2D timeline.

```vela
!vela 0.5;
svg "0 0 320 180" {
  !timeline dur=4s samples=60 repeatCount=indefinite {
    !space3d {
      !camera eye=$(t=>[Math.sin(2*Math.PI*t),1,9]) target="0 0 0";
      !intrinsic 260 260;
      !light direction=$(t=>[2*Math.cos(2*Math.PI*t),1,2]) ambient=.4;
      g transform=$(t=>"rotateY("+35*Math.sin(2*Math.PI*t)+")") {
        rect -.12 -2 0 .24 2 fill=#254562;
        plane -2 -.25 .1 4 2 viewBox="0 0 120 60" fill=#164463 {
          circle 30 30 12 fill=gold {
            animate cx values=$([30,90,30]);
          }
        }
      }
      rect -.25 -2 2 .5 3 fill=#ed594e;
    }
  }
}
```

**Timing and sampling**

- 3D functions require an enclosing `!timeline` or a previously declared `!orbit`. Wrapping a static scene alone produces no motion. Within a timeline, 3D animation inherits the timing attributes and sampling settings in section 2.5. A 3D track requires a finite duration and defaults to 8 seconds. The view rotates automatically only with `!orbit`.
- For a standalone `!orbit`, `angle` defaults to 360 and may be negative. `dur` defaults to 8 seconds and accepts positive values in s or ms. `repeatCount` defaults to `indefinite` and also accepts integers from 1 to 1000000. Finite repetition holds the last frame. For uniform sampling, `samples` defaults to 48 and accepts integers from 2 to 2048. Alternatively, supply `keyTimes` as in section 2.5. For example, `!orbit 60 dur=4s keyTimes=$([0,.2,.8,1]);` samples angles of 0°, 12°, 48° and 60°.
- When combined, `!orbit` can override timeline defaults for `dur` and `repeatCount` independently. Specifying `samples` or `keyTimes` replaces inherited sampling settings within this space only. Here `samples` may be 1. To change sampling times, declare `!orbit` before sampling the first 3D function. Each frame first determines the current camera, then orbits the current target by `angle*t`.
- Declarations are collected in source order. For each dynamic declaration, its function fields receive `(t,i)` at successive sampling times. Each directive evaluates fields in written order and copies returned vectors immediately. Random draws and assignments in callbacks take effect on every call. Macros, mesh topology, static expressions and plane content execute only once through normal program evaluation. Subsequent spaces inherit the first frame's camera and intrinsics.

**Animatable fields**

| Declaration | Value at each sample |
| --- | --- |
| `transform` on a 3D `g` or primitive | Transform string, 16-element array or 3D matrix object as in section 9.3, relative to the original local coordinates. Parent and child transforms compose at the same instant. Siblings share their parent transform. |
| `!camera` | `eye`, `target` and `up` are three-component vectors. Individual coordinates, `near` and `far` also work. A single positional vector can give three eye coordinates or six eye and target coordinates. |
| `!intrinsic` | `fx fy cx cy` are numeric. `mode` is `ortho` or `perspective`. |
| `!light` | `direction` or one positional vector gives the light direction. Separate `x y z` fields also work. `ambient` gives the ambient fraction. With `lights`, a callback `(t,i)=>[…]` returns the light array at that time. |

All these fields accept constants or functions. Do not specify a vector and its components twice. Each frame uses transformed face normals for lighting. Reflection and nonuniform scaling affect normals. After positioning all objects, the renderer recomputes clipping, visibility and projection in a shared space. Even after a full camera orbit, independent motion ends at its `t=1` result.

**Output and interpolation**

Static attributes keep one value. Moving attributes use SVG `animate`. Components sharing a dynamic `g` transform switch outlines together. Within one `!space3d`, the compiler can also identify connected components through shared 3D edges, relative motion, grouping, macro instances and stroke positions. Primitives identified as one assembly share sample times and transition boundaries. Others can interpolate independently. Grouping and macro invocation alone do not force all children to synchronize.

Paths can interpolate continuously when visible faces, segments and clipping sources remain stable and projection error stays within tolerance. If the outline changes, the arc sweep reverses or correspondence is uncertain, a local interval may hold the previous pose until the next sample. Animated analytic curves use `A` commands. When an object or camera moves, textures on `plane` and `mesh` with `uv` switch together with the visible outline at the specified sample times.

In intervals where occlusion may change, the compiler can estimate intermediate positions from collected poses and sample visibility again. Extra sampling does not rerun functions or change `i`, random sequences or other side effects. Refinement is bounded. Complex scenes may use only the original samples and brief crossings may go undetected. Specify critical times explicitly in `keyTimes`.

### 9.6 Compile-time projection queries

Inside the root `svg`, `camera.project(P, angle=0)` projects world point P into root canvas user coordinates. P uses the 3D vector format from section 9.2. The optional angle in degrees orbits relative to the current camera in the direction of `!orbit`. The query leaves the camera unchanged and emits no nodes.

Inside `!space3d`, the query uses the configured camera and intrinsics. In a 3D sampling function, it uses the settings already in effect at the current sample time, including any earlier orbit angle. An explicit `angle` adds to that angle. A configuration function's own settings take effect only after it evaluates. Statements outside sampling use the first frame. Outside a space the query uses the last completed space's settings, or defaults before the first configuration. It ignores local 3D group transforms and enclosing SVG transforms.

- If depth D is below the near distance or above the far distance, the result is `null`. Both boundary planes are included.
- Otherwise the result is `[u,v,sx,depth,sy,inView]`. `depth` is D and `sx=fx·k` and `sy=fy·k` are horizontal and vertical camera projection scales. The result retains computational precision.
- Beyond a canvas side, the query still returns projected coordinates with `inView` set to `false`. This flag checks only the view frustum. It cannot detect mesh occlusion.

The following 2D marker follows camera motion. The point stays between the near and far planes.

```vela
!vela 0.5;
svg "0 0 240 160" {
  !space3d { !camera 0 4 8; !intrinsic 240 240; }
  const track=t=>camera.project([2,0,0],360*t);
  !timeline dur=6s samples=72 repeatCount=indefinite {
    g {
      animateTransform transform translate values=$(t=>track(t).slice(0,2));
      circle 0 0 6 fill=coral { animate r values=$(t=>.22*track(t)[2]); }
    }
  }
}
```

### 9.7 2D SVG on a plane

`plane x y z width height viewBox="u v w h" tolerance=.75 { … }` places a double-sided opaque rectangle in the local XY plane. `(x,y,z)` is the lower-left corner. `width` and `height` are positive world lengths. The `viewBox` defaults to `0 0 width height` and its upper-left corner maps to `(x,y+height,z)`. Content extends right and down, scaling independently on each axis to fill the rectangle. The back shows a mirror image.

The child block uses ordinary 2D SVG syntax and supports macros, references and animation. It cannot contain a nested 3D space. Definitions appear once and IDs are shared across the document. Avoid the internal ID prefix `__vela_plane_`. A `use` element references the pattern, which may affect selectors and event targets that depend on the original DOM hierarchy.

The backing defaults to white and rejects `fill=none`. Directional lighting affects only the backing. The pattern keeps its colors and transparent areas reveal the backing. The entire rectangle participates in depth testing. Pattern and backing share a visibility boundary that clips projected content.

Orthographic projection and planes at constant depth use one affine transform. Tilted planes in perspective use a piecewise affine approximation. Positive `tolerance` controls within-piece geometric mapping error in root canvas units and defaults to 0.75. It places no bound on browser antialiasing or blending across edges. Smaller values increase the triangle count and SVG size.

### 9.8 Mesh textures

`mesh $V $F uv=$UV { … }` maps 2D SVG onto a mesh surface. Supply `uv` and the 2D child block together. Textures require `mode=solid`. The base color defaults to white and rejects `fill=none`. The child block, directional lighting, visibility and `tolerance` follow section 9.7.

- `uv` gives coordinate pairs in vertex order as `[[u,v],…]`, a flat array or a coordinate string. Each vertex needs exactly one pair with both components in [0,1]. To use different UVs at the same position on opposite sides of a seam, duplicate the vertex and index each copy separately.
- The texture `viewBox` defaults to `0 0 1 1`. With `viewBox="x y w h"`, `[u,v]` maps to `(x+u*w, y+v*h)` in the pattern. `[0,0]` is the upper left and `[1,1]` the lower right.
- Each face splits into a triangle fan in index order starting at the first vertex. New internal diagonals receive no stroke. Mirrored mappings are allowed. UV triangles must be nondegenerate. Each triangle displays its pattern only on its visible portion.

This mesh folds toward the viewer at its center. Both faces share a pattern that continues across the fold.

```vela
!vela 0.5;
const V=[[-2,1,0],[0,1,1],[2,1,0],[-2,-1,0],[0,-1,1],[2,-1,0]];
const F=[[0,3,4,1],[1,4,5,2]];
const UV=[[0,0],[.5,0],[1,0],[0,1],[.5,1],[1,1]];
svg "0 0 240 140" {
  !space3d {
    !intrinsic 480 480;
    mesh $V $F uv=$UV viewBox="0 0 200 100" {
      rect 0 0 200 100 fill=#244363;
      circle 100 50 32 fill=#ffc46b;
      line 0 72 200 72 stroke=white stroke-width=4;
    }
  }
}
```

### 9.9 3D modeling library

Use [named imports](#111-imports-and-exports) from `std:3d`. The module requires the [C++ 3D extension](native-3d.md#installation-and-verification). Drawing primitives directly in `!space3d` and calling `camera.project` require no import.

Modeling functions build geometry objects at compile time. Spread an object onto a `mesh` in `!space3d` to draw it. Each use of the same object can have a separate style and transform.

```vela
!vela 0.5;
import {lathe, box} from "std:3d";

const post=lathe([[0,-1],[.32,-1],[.32,-.8],[.2,-.7],[.2,1],[0,1]],16);
svg "0 0 320 200" {
  !space3d eye="3 2 7" light="-2 5 4" {
    for(const x of [-2,0,2]) {
      mesh ...post transform=$(`translate(${x} 0 0)`) fill=#a54532;
    }
    mesh ...(box(5,.3,1)) transform="translate(0 1.15 0)" fill=#dbad68;
  }
}
```

A geometry object has nonempty `vertices` (an array of XYZ triples) and `faces` (an array of index arrays). Optional `edges`, `groups` and `uv` record stroke candidates, per-face groups and per-vertex texture coordinates. Spreading the whole object retains these fields. With `uv`, also provide the 2D child block from section 9.8. Input coordinates and vectors are numeric arrays with finite components of absolute value at most `1e24`. Lengths and primitive radii must be positive. Segment counts are integers up to 4096 and at least 3 unless stated otherwise.

#### Primitives

These primitives are centered at the origin with faces wound counterclockwise as seen from outside. Values after equals signs are defaults for omitted arguments.

| Function | Geometry |
| --- | --- |
| `box(w=1,h=w,d=w)` | Width, height and depth along X, Y and Z. `box(2)` is a cube with edge length 2. |
| `sphere(r=1,n=24,m=12)` | Radius `r`, `n` segments around Y and `m` segments from south to north pole, with `m≥2`. |
| `cylinder(r=1,h=1,n=24)` | Cylinder along Y with radius `r`, height `h`, `n` segments around the circumference and caps at both ends. |
| `cone(r=1,h=1,n=24)` | Cone with base radius `r`, height `h`, `n` segments around the circumference, a closed base and the tip toward positive Y. |
| `torus(R=1,r=.25,n=36,m=16)` | Ring in the XZ plane with major radius `R` greater than tube radius `r`. Uses `n` segments around the ring and `m` around the tube. |
| `icosahedron(edge=2)` | Regular icosahedron with edge length `edge` |

#### 3D curves

`bezier(points)` builds a quadratic or cubic Bézier curve from 3 or 4 XYZ control points. `catmullRom(points,closed=false)` builds a centripetal Catmull–Rom spline through at least two XYZ points. Adjacent points must differ. `closed` is a boolean. A closed curve may repeat its first point at the end and must retain at least three points after removing that repetition.

Curves are immutable, copy their control points at construction and must have positive length. Below, `u` is a fraction of arc length in [0,1]. Numerical integration approximates arc length. On a closed curve, `u=1` and `u=0` give the same point, tangent and frame.

| Method | Return value |
| --- | --- |
| `c.getLength()` | Total curve length |
| `c.getPointAt(u)`, `c.getTangentAt(u)` | XYZ position or unit tangent |
| `c.getFrameAt(u)` | 3D matrix with its local origin on the curve, positive Z along the tangent and X and Y parallel transported along the curve. Closed curves correct twist at the seam. |
| `c.getSpacedPoints(n)` | `n+1` points dividing the curve into n equal arc lengths, including both endpoints. `n` is an integer from 1 to 4096. |

```vela
!vela 0.5;
import {bezier,box} from "std:3d";
const rail=bezier([[-3,-1,0],[0,3,1],[3,-1,0]]);
svg "0 0 320 180" {
  !space3d dur=3s samples=24 light="-1 2 3" {
    polyline $(rail.getSpacedPoints(48)) stroke=#627890;
    mesh ...(box(.4,.4,.8)) transform=$(t=>rail.getFrameAt(t)) fill=#df8732;
  }
}
```

#### Profiles and surfaces

- `extrude(profile,depth)` extrudes from `z=0` to `z=depth`, generating two caps and side faces. `profile` accepts one or more lists of `[x,y]` points. Each ring needs at least three distinct points and uses Y up. Rings close automatically and may repeat their first point at the end. An SVG path string or `Path2D` also works if every subpath closes with `Z` or `z`. Path conversion negates Y and samples each Bézier segment or nondegenerate arc into 16 line segments at equal parameter intervals. Concave profiles are allowed. Multiple rings form holes by the even-odd rule. Contours cannot cross themselves or each other, touch tangentially or double back and overlap.
- `lathe(profile,n=32)` revolves a polyline of at least two `[r,y]` points once around Y. Each ring starts at `[r,y,0]` and samples toward positive Z. Radius `r` is nonnegative. Adjacent points must differ and cannot both lie on the axis. A zero-radius endpoint closes on the axis. Other ends stay open. Repeating the first point at the end closes the profile, which then needs at least three distinct points.
- `loft(rings)` connects corresponding vertices of at least two successive XYZ rings without caps. Each ring must have the same number of points, at least 3, with corresponding starting points and winding. Each ring closes automatically. Do not repeat its first point.
- `sweep(radius,path,n=16)` sweeps a circular tube of radius `radius` along an XYZ polyline with `n` segments around the circumference. `sweep(profile,path)` uses an automatically closed 2D profile with at least three points and nonzero area. The section is perpendicular to the path tangent and oriented by parallel transport. The path needs at least two points, with no coincident neighbors or immediate reversals. Open paths have no caps. Repeating the first point at the end closes the path and requires at least three distinct points. Both forms accept a curve object for `path`, equivalent to passing `path.getSpacedPoints(64)`.
- `surface(fn,nu,nv,options={})` samples the unit square. For each row `v=j/nv` it visits `u=i/nu` from left to right, calls `fn(u,v)` and copies the returned `[x,y,z]`. The cross product of the u and v directions defines the front. By default, each direction needs at least one segment and includes parameters 0 and 1. Boolean options `closedU` and `closedV` default to `false`. A closed direction requires at least 3 segments, skips parameter 1 and connects the last column or row to the first.

`loft`, `sweep` and `surface` split nonplanar or concave quads when generating meshes. Internal diagonals receive no stroke. Avoid coincident adjacent samples and degenerate cells.

#### Transforming, joining and texturing geometry

The functions below return independent geometry objects. They preserve input face order and leave the original arrays unchanged.

- `transform(geometry,matrix)` applies a 3D affine matrix object or a column-major 16-element array from section 9.3 to the vertices. Indices, `edges`, `groups` and `uv` stay unchanged. Reflection reverses face orientation.
- `join(geometries)` concatenates a nonempty array in order. It offsets vertex indices by the total vertex count of preceding inputs without welding coincident points. Groups receive consecutive numbers starting at 0 in order of first appearance within each input. Inputs never share group numbers. Each ungrouped input gets one group. If any input specifies `edges`, others receive their default edge sets. Either all inputs must supply `uv` or all must omit it.
- `uv(geometry,mode="auto")` generates or replaces per-vertex `[u,v]` pairs. `"box"` uses planar projection along each face's dominant normal axis. `"cylinder"` and `"sphere"` use cylindrical and spherical mappings around Y. `"auto"` recognizes uniformly segmented surfaces of revolution around Y, including spheres and tori, and uses `"box"` elsewhere. It duplicates vertices at seams and poles as needed, remapping face and stroke indices while preserving each original edge's stroke selection. Degenerate mappings fall back to planar projection. A second degeneracy is an error. Use the result directly, as in `mesh ...(uv(box(2))) { circle .5 .5 .3 fill=red; }`.

#### Queries and vector operations

| Function | Return value |
| --- | --- |
| `bounds(geometry)` | Local axis-aligned bounding box `{min,max,center,size}` of the nonempty XYZ list in `geometry.vertices`. Each field is a three-component array. |
| `faceNormal(geometry,faceIndex)` | Unit normal from vertex winding for the face at the given zero-based index |
| `raycast(geometry,origin,direction)` | Nearest double-sided hit from `origin` along nonzero `direction`, as `{point,distance,normal,faceIndex}`, or `null` on a miss |
| `dot(a,b)` | Dot product of two three-component vectors |
| `cross(a,b)` | Right-handed cross product |
| `normalize(v)` | Unit vector in the direction of the three-component vector `v`. A zero vector is an error. |
| `project(view,point)` | Projection of world `point` through an explicit camera, with the same return format and clipping rules as `camera.project` in [section 9.6](#96-compile-time-projection-queries) |

Face queries use the geometry's own coordinate system. Queried faces must be planar convex polygons. Ray directions are normalized automatically and `distance` is actual distance. Hits on a boundary or at the ray origin count. Parallel faces are skipped. Equal distances favor the earlier face. The `normal` follows face winding.

`project` works independently in 2D SVG without reading or changing the current 3D camera. `view` is a plain object accepting three-component arrays for `eye`, `target` and `up` along with `near`, `far`, `mode`, `fx`, `fy`, `cx` and `cy`. See section 9.2 for meanings and defaults. Specify the viewport with a `viewBox` array or string, or omit it to use the root canvas. Outside a canvas, provide `viewBox` or all four `fx fy cx cy` fields. With only complete intrinsics and no canvas, clipping checks just the near and far planes.

```vela
!vela 0.5;
import {project} from "std:3d";

svg "0 0 240 160" {
  const view={eye:[3,2,7],fx:180,fy:180};
  for(const point of [[0,0,0],[0,1,0],[0,2,0]]) {
    const p=project(view,point);
    if(p && p[5]) {
      circle $(p[0]) $(p[1]) $(.1*p[2]) fill=#168197;
    }
  }
}
```

## 10 Sound events

`!sound [track_id] duration wave [begin=time];` emits a sound in 2D content inside the root `svg`. Two positional arguments use track 0. With three, the first is an integer track ID from 0 to 255. Use `const` to name tracks. The only named argument is `begin`. An attribute spread can also supply it. Write a waveform function directly or compose one with the [audio library](#105-audio-library).

```vela
!vela 0.5;
import {noise} from "std:audio";
svg "0 0 40 40" {
  const ts=[.5,.54,.66], drum=1;
  !timeline $ts {
    circle 20 20 6 { animate r values=$((t,i)=>[6,12,6][i]); }
  }
  !sound $drum $ts $((s,n)=>.2*noise(n,42)*Math.exp(-40*s));
}
```

### 10.1 Start time and duration

- `!sound [track_id] $ts $wave;` accepts the time marker array from [section 2.5](#25-timelines-and-function-sampling) in the duration position. The first and last markers are captured as absolute start and end times when reading the arguments. This form ignores the timeline start and disallows `begin`. Intermediate markers neither split the sound nor reset the callback. Use `ts[i]-ts[0]` for local seconds in the waveform function.
- With a separate duration, `duration` is finite and positive and `begin` is a finite nonnegative absolute start time. Numbers denote seconds. Values such as `.16s` and `160ms` also work. Interpolated expressions may return numbers or strings in the same format.
- With a separate duration and no `begin`, the event inherits the current `!timeline` start, defaulting to 0 if both omit it. If the timeline start uses a different format, supply `begin` explicitly. An event's explicit value overrides the default. Even on a timeline starting at 1 second, `begin=200ms` starts at 0.2 seconds. Nested timelines set their own starts. Timeline `dur` does not truncate sound.
- A timeline containing sound must omit `repeatCount` or set it to 1 and cannot specify `repeatDur` or `end`. Visual-only timelines may loop. Use loops to generate repeated sound events or loop the whole work in a player.
- Each execution of `!sound` creates one event, committed with the same batch of nodes. A 2D child block in `plane` or `mesh` with `uv` may emit sound. A 3D geometry block cannot emit sound directly. Repeated visual sample times, projection, clipping, texture triangles and SVG `use` never retrigger a sound.

### 10.2 Waveform sampling

Let `Fs=sampleRate` and `Q(x)=floor(x×Fs+0.5)` with time in seconds. An event occupies the global frame interval `[K,K+N)` with length `N` of at least 1.

- For an explicit duration, `K=Q(begin)` and `N=Q(duration)`. Independent rounding of the start and length can cause a one-frame overlap or gap between adjacent events.
- For time markers, `K=Q(ts[0])` and `N=Q(ts.at(-1))-K`. Adjacent events sharing an endpoint meet exactly.

Fields evaluate from left to right. At the declaration, `wave(s,n)` runs for `n=0…N−1` in order, where `s=n/Fs` is local time in seconds. Return a finite number or a pair of finite numbers `[left,right]`. Keep the same form throughout the event. Each frame is immediately copied as finite float32 values. Visual callbacks use normalized time `t`. Sound and visuals can [share a beat table](../examples/beats.vela) by multiplying `t` by the animation duration in seconds to obtain a time offset.

Waveform functions follow the usual closure and side effect rules. Changing the sample rate changes the call count. Writes to enclosing variables or calls to `Math.random()` may affect subsequent graphics. Import `noise` from `std:audio` for reproducible noise.

Visual-only compilation still evaluates and checks sound declaration arguments in order. When the compiler can prove that sampling cannot affect later evaluation, it skips waveform callbacks and their sampling budget. With observable or uncertain side effects, sampling runs in order. Visual-only compilation omits mixing. Full media compilation, `check` and `steps` execute all sound events and check the samples and mix.

### 10.3 Mixing

All tracks share a timeline. By default, all events enter the mix. Track selection changes only which events are mixed, preserving evaluation, sampling and original order for every event. All tracks extend to the latest end frame across all events. Unused tracks are silent. Peak checks apply only to the selected mix.

Audio frame 0 coincides with SVG time 0. Gaps are silent. A scalar feeds both channels equally. Each channel accumulates in binary64 in event submission order. Individual sources may exceed `[-1,1]`. The mix peak is checked before final float32 conversion. Out-of-range values raise `E_AUDIO_CLIP` by default. With `clip=hard`, values clamp to the bounds and affected frames are counted. WAV export quantizes each sample `x` to `floor(x×32768+0.5)` and clamps it to `[-32768,32767]`.

### 10.4 MDCT waveforms

`mdct(data)` from `std:audio` validates and captures spectral data at call time and returns a reusable mono waveform function. Later input array mutations have no effect. The first in-range read performs the inverse transform and caches the result. Visual code can also read the waveform directly. `!sound` sets the track, start and duration.

```vela
!vela 0.5;
import {mdct} from "std:audio";
const frames=[-9,0,-12].map(d=>[d,[27,9,-9]]);
const bands=[[92,104,[0,-24],[2,-48]]];
const voiceData=[
  [16000,512,9],
  [1,-12,frames,bands],
  [6,-18,frames]
];
const voice=mdct(voiceData);
svg { !sound 1 288ms $voice begin=1s; }
```

`data` is an array `[[rate,hop,quant],...groups]`. The first item holds three positive integers giving the source sample rate in Hz, the number of source samples between adjacent frame centers and the maximum absolute quantized coefficient. Frames below are spectral frames numbered from 0. With `H=hop`, frame `m` is centered `m*H/rate` seconds after the event starts. The window spans `2*H` source samples.

| Item | Array | Meaning |
| --- | --- | --- |
| Group | `[start,gainDb,frames,bands]` | Starts at frame `start` within the event and shares base gain `gainDb`. The data determines the group length. Optional `bands` defaults to `[]`. |
| Frame | `[gainOffsetDb,...runs]` | `frames[i]` represents frame `start+i`. The gain offset applies only to this frame's main spectrum. `[0]` occupies one frame with a zero main spectrum. |
| Run of bins | `[k,...q]` | Writes one or more signed integers in `[-quant,quant]` starting at bin `k`. Unwritten bins are zero. |
| Noise band | `[lo,hi,...points]` | Fills bins in `[lo,hi)` with noise wherever the main spectral coefficient is zero. |
| Control point | `[i,db]` | Frame index relative to the group start and decibels relative to the group's base gain. Each band needs at least one point, with strictly increasing frame indices. |

In the example, frames are 32 ms apart. `[27,9,-9]` sets bins 27 and 28 to 9 and −9 respectively. Both groups reuse the same three frames. The second starts 160 ms later, attenuates the main spectrum by 6 dB and omits noise bands.

`groups`, `frames` and `bands` are lists of groups, frames and noise bands respectively. Each can be empty. Frame and bin indices are nonnegative integers. Each frame has `H` bins. Runs within one frame must stay in bounds and cannot overlap. Bands satisfy `0≤lo<hi≤H` and cannot overlap within a group.

All decibel values, sums of group gain and offsets in decibels, converted gains and accumulated coefficients for any frame and bin must be finite. Integer magnitudes cannot exceed 9007199254740991, including absolute frame indices `start+i` and noise indices `m*H+k`. Invalid structure, type or range raises `E_TYPE`. The array length budget limits window length.

**Coefficients** Bin `k` has center frequency `(k+0.5)*rate/(2*H)` Hz. Let `G(d)=10**(d/20)`. A quantized value `q` gives the following main spectral coefficient.

```text
G(gainDb + gainOffsetDb) × q × |q| / quant²
```

**Noise** Each band interpolates decibels linearly by frame index between the first and last control points, with no fill outside that interval. A band may extend past the end of `frames`. Missing frames act as `[0]`. Let `d` be the interpolated value. For each bin to fill in the band, take `noise(m*H+k,42)`. Scale the resulting values uniformly so their Euclidean norm equals `G(gainDb+d)`. An all-zero set stays zero.

**Synthesis** Compute the main spectrum and noise independently for each group. Sum all groups' coefficients by absolute frame `m` and bin `k` to obtain `a[m,k]`, then perform an inverse transform for that frame. Add the following value to source sample `(m−1)H+r` for `0≤r<2H`, discarding negative indices. Windows extend across group boundaries.

```text
w(r) = sin(π(r+0.5)/(2H))
x(r) = w(r) × Σₖ a[m,k] cos(π(r+0.5+H/2)(k+0.5)/H)
```

The returned function reads only its first argument `s`, a finite local time in seconds. Negative times return 0. Other times map to source position `s*rate`. Fractional positions interpolate linearly between adjacent samples. Samples with no contribution are zero. `!sound` still samples at `sampleRate` and discards everything beyond the event duration.

### 10.5 Audio library

Use [named imports](#111-imports-and-exports) from `std:audio`. The three circles below expand and sound in sequence. Horizontal position controls stereo panning. Each note's time markers control both the radius change and the sound's start and end.

```vela
!vela 0.5;
import {sine,fade,gain,pan} from "std:audio";
svg "0 0 160 40" {
  for(const [at,x,f] of [[0,20,440],[.3,80,554],[.6,140,660]]){
    const ts=[at,at+.02,at+.2];
    !timeline $ts {
      circle $x 20 5 fill=#168197 {
        animate r values=$((t,i)=>[5,14,5][i]);
      }
    }
    const note=fade(gain(sine(f),.15),.2);
    !sound $ts $(pan(note,x/80-1));
  }
}
```

In the tables, `w` denotes a [waveform function](#102-waveform-sampling), either a handwritten callback or a library waveform. Apart from `noise` and unit conversions, all functions below return waveform functions. Construction captures parameters and input data. Handwritten callbacks evaluate during sampling. All time parameters use seconds and frequencies use Hz. Numbers must be finite. Equals signs indicate default values.

**Dynamic parameters** Oscillator frequency `freq`, duty cycle `duty`, gain `value`, pan `p`, filter frequency `f` and quality factor `q` accept either numbers or mono functions `(s,n)=>number`. Constants are checked at construction and callback results at each frame. For example, `sine(s=>440+8*Math.sin(32*s))` produces vibrato. `lowpass(saw(110),envelope([[0,3000],[.2,500]]))` progressively filters out high frequencies over 0.2 seconds.

**State and channels** Each `!sound` event starts the library oscillators, filters and delay lines from their initial state. Repeated references to one library waveform within a composition, as in `stereo(w,w)`, evaluate that waveform once per frame. Handwritten callbacks retain their normal closure and side effect semantics. Using the same handwritten callback as two inputs calls it twice per frame. Processors preserve the input channel count unless specified otherwise. Fades, delay and reverb never extend an event. Allow enough duration in `!sound` to retain the tail.

**Direct sampling** Fixed-frequency oscillators, `envelope`, `sample` and similar sources accept direct reads at local times. For example, `sine(1)(.25)` returns 1. Dynamic-frequency oscillators, pink noise, filters, delays, reverb, compressors and waveforms containing these processors depend on earlier samples. For direct calls, start at `n=0` and pass `s=n/sampleRate` in order. The second argument `n` is optional. Starting again at 0 restarts sampling. Direct reads inside and outside events keep separate state.

#### Sources and units

| Function | Result |
| --- | --- |
| `sine(freq)`, `saw(freq)`, `square(freq,duty=.5)`, `triangle(freq)` | Mono sine, sawtooth, pulse and triangle waves. Phase starts at 0 cycles. At fixed frequency it equals `s*freq`. A frequency function advances it by `freq/sampleRate` each frame. Require `0≤freq≤sampleRate/2` and `0<duty<1`. PolyBLEP smooths sawtooth and pulse discontinuities. PolyBLAMP smooths triangle corners. |
| `noise(n,seed=0)` | One deterministic noise value in [−1,1). `n` and `seed` are integers from 0 to 9007199254740991. Take value `n+1` of the seeded SplitMix64 sequence, multiply by 2 and subtract 1. Independent of `Math.random()` and `!seed`. |
| `white(seed=0)`, `pink(seed=0)` | Mono white or pink noise with the same seed range as `noise`. White sample `n` equals `noise(n,seed)`. Pink noise sums noise sources updated at different rates. |
| `sample(data,rate=sampleRate)` | Copies a nonempty PCM array of all numbers or all `[left,right]` pairs. `rate` is a positive safe integer. Equal rates read original frames directly. Otherwise the function linearly interpolates adjacent samples at `s*rate`, with out-of-range samples set to 0. |
| `mdct(data)` | Decodes grouped spectra. See [section 10.4](#104-mdct-waveforms). |
| `hz(midi)`, `amp(db)`, `db(amp)` | Numeric conversions. `hz` uses equal temperament, `440*2**((midi-69)/12)`. `amp` converts decibels to a linear amplitude ratio with `10**(db/20)`. `db` inverts this for positive ratios. |

#### Envelopes and composition

| Function | Result |
| --- | --- |
| `fade(w,d,a=.005,r=.02)` | Linear fade in over `a` seconds and fade out over `r` seconds within duration `d>0`. Overlap uses the smaller gain. Both fade times are nonnegative and 0 skips the respective fade. Silence outside the interval. |
| `adsr(d,a,decay,sustain,r)` | Mono linear envelope suitable as the second argument of `gain`. Rises from 0 to 1 over `a` seconds, falls to `sustain` over `decay` seconds, holds and drops to 0 over the final `r` seconds. Duration `d>0`. The three stage durations are nonnegative and sum to at most `d`. Sustain lies in [0,1]. The envelope is zero outside the interval. |
| `envelope(points)` | Mono envelope linearly interpolated from a nonempty list of `[[seconds,value],...]` points copied at construction. Times are nonnegative and strictly increasing. Holds the nearest endpoint outside the interval. |
| `gain(w,value)` | Multiplies each channel by linear amplitude ratio `value`. |
| `mix(...waves)` | Adds one or more waveforms per channel in argument order without normalization. If any waveform is stereo, mono values feed both channels. |
| `pan(w,p)` | Distributes a mono waveform between channels with equal-power gains `sqrt((1-p)/2)` and `sqrt((1+p)/2)`. −1 is hard left, 0 center and 1 hard right. |
| `stereo(left,right)` | Two mono waveforms as the left and right channels |

#### Filters and effects

| Function | Processing |
| --- | --- |
| `lowpass(w,f,q=.707)`, `highpass(w,f,q=.707)`, `bandpass(w,f,q=1)`, `notch(w,f,q=1)` | Low-pass, high-pass, band-pass and notch filters. A second-order state-variable filter processes each channel separately. Require `0<f<sampleRate/2` and `0.001≤q≤1000`. |
| `delay(w,time,feedback=0,mix=.5)` | Delay of `0<time≤10` seconds rounded to the nearest sample, with at least one sample. Feedback lies in (−1,1). Wet fraction `mix` ranges from 0 for dry only to 1 for delayed only. |
| `reverb(w,decay=1.5,mix=.25)` | Four parallel feedback delay lines generate reverb. The time for a 60 dB decay satisfies `0<decay≤60`. `mix` works as in `delay`. |
| `compress(w,threshold=-18,ratio=4,attack=.01,release=.1)` | Compresses amplitudes above the threshold. Stereo channels share gain based on the larger peak. Threshold lies in [−300,0] dB, ratio is at least 1 and attack and release times are positive. |
| `limit(w,ceiling=1)` | Clamps each sample to `[-ceiling,ceiling]` with a positive ceiling. The final mix still undergoes peak checks under [section 10.3](#103-mixing). |
| `distort(w,drive=1)` | Applies `tanh(drive*x)` to each sample `x` with positive drive. |

## 11 Modules

Each file can statically import named bindings from the standard library or other `.vela` files. The entry file emits the document. Library files declare reusable computations, graphics and sounds. The entry and each library declare versions independently and can use different version numbers.

### 11.1 Imports and exports

`lights.vela`

```vela lights.vela
!vela 0.5;
const glow="#ed943f";
export const radius=8;
export function slot(i){return 20+30*i;}
export macro lantern(x,y,r=radius){
  ellipse $x $y $r $(r*1.2) fill=$glow {
    animate opacity values=$([.6,1,.6]);
  }
}
```

`main.vela`

```vela main.vela
!vela 0.5;
import { lantern as lamp, slot } from lights;
svg "0 0 100 40" {
  !timeline dur=2s repeatCount=indefinite {
    for(let i=0;i<3;i++){ lamp(slot(i),20); }
  }
}
```

- `import` statements immediately follow the version declaration and precede other top-level statements. A file import needs at least one name in braces. Named lists allow a trailing comma. `as` gives a local alias. Without it, the exported name is used. Other statements can still use `as` and `from` as identifiers.
- A standard module name `stdModule` must use single or double quotes without escapes. `import {box as cuboid} from "std:3d";` binds `box` from the [3D modeling library](#99-3d-modeling-library) as `cuboid`. `import {sine} from "std:audio";` imports the sine oscillator from the [audio library](#105-audio-library). Other names starting with `std:` are errors. Both standard modules allow empty lists and use no file lookup.
- A bare identifier after `from` names a module in the same directory. `from lights` means `from "./lights.vela"`. The compiler resolves it relative to the importing file without reading a variable of that name or searching other directories. Both forms share a single initialization when they resolve to the same file.
- For imports across directories, filenames with hyphens or names matching reserved words, use quoted relative paths such as `from "../lib/lights.vela"` or `from "./night-sky.vela"`. A `modulePath` uses single or double quotes with no escapes, begins with `./` or `../`, ends with `.vela` and uses `/` as its directory separator. The host restricts access to the allowed project scope.
- `export` can modify top-level `const`, `function` and `macro` declarations. Multiple bindings and destructuring declarations export all their names. Other declarations stay private to the file. Imported names share a namespace with top-level declarations and cannot collide. Inner scopes may shadow imports.
- Imported bindings are read-only. Their arrays and objects retain the reference semantics of section 4. This syntax excludes default imports, namespace imports, re-exports and dynamic imports.

### 11.2 Initialization and calls

Before evaluation the compiler checks syntax and export names across all dependencies. If the entry or a dependency imports `std:3d`, linking loads the C++ 3D extension. An unavailable extension raises `E_BACKEND` at the import even with an empty list or no calls to the imported functions. The compiler visits imports depth first in each file's written order, initializes dependencies first and runs the entry last. Circular imports are errors. Each module initializes once per compilation. Bindings imported from the same module through multiple paths share their values. Separate compilations share no module state.

A library allows only imports and declarations of `const`, functions and macros at the top level. Library initializers and the functions they call cannot execute `!seed`, `Math.random()`, `getCTM()`, `getLocalMatrix()` or `camera.project()`. Put these operations in functions or macros called during entry execution. Initializers can use `noise(n,seed)` and `mdct(data)` from `std:audio`.

Functions and macros capture the lexical environment of their declaration. In the example, `lamp` can access `glow` and `radius` even though the entry does not import them. Macro calls inherit the timeline, transforms, 3D space and audio track context at the call site. Place geometry macros that occlude one another directly in the same `!space3d`. Macros emit nodes or sound events only when called. Each call expands independently. IDs and local references resolve across the entire SVG. Use parameters to give repeated calls distinct IDs.

## Appendix Grammar summary

Square brackets mark optional items, braces mark repetition and double quotes mark terminals. See section 4 for `expr` operators and precedence. A `computationBlock` contains only computation statements. Nested branches and loops inherit this restriction. The patterns below apply to declarations and parameters. Destructuring assignment can also replace binding targets with writable properties or indexed elements. Parameters, destructuring patterns and jumps must meet the contextual rules in sections 5 and 6. Section 9 restricts where `space`, `setting` and spatial primitives can appear. In `rawText`, the two runs of `=` have equal length and `rawCharacters` stops at the first matching closing delimiter (section 2.3).

```ebnf
file       = "!vela" version ";"
             ( { import } { visual | export } | "!raw-svg" string ";" ) ;
version    = digit { digit } "." digit { digit } ;
digit      = "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" ;
import     = "import" "{" ( names "}" "from" ( identifier | modulePath )
                          | [ names ] "}" "from" stdModule ) ";" ;
names      = named { "," named } [ "," ] ;
named      = identifier [ "as" identifier ] ;
export     = "export" ( "const" initialized { "," initialized } ";" | function | macro ) ;
visual     = statement | element | special | macro | space | setting | timeline | sound ;
sound      = "!sound" [ value ] value value { attribute | spread } ";" ;
timeline   = "!timeline" [ value ] { attribute | spread } block ;
space      = "!space3d" { attribute | spread } block ;
setting    = ( "!camera" | "!intrinsic" | "!light" | "!orbit" )
             { value } { attribute | spread } ";" ;
element    = name { value } { attribute | spread } ( ";" | block | rawText ) ;
rawText    = "{" { "=" } "|" rawCharacters "|" { "=" } "}" ;
attribute  = name "=" value ;
spread     = "..." ( identifier | "(" expr ")" ) ;
value      = atom | string | "$" identifier | "$(" expr ")" ;
name       = QName | quotedQName ;
special    = ( "!text" | "!cdata" | "!comment" ) value ";"
           | "!pi" target value ";" ;
block      = "{" { visual } "}" ;
macro      = "macro" identifier parameters block [ ";" ] ;
parameters = "(" [ parameter { "," parameter } [ "," ] ] ")" ;
parameter  = pattern [ "=" expr ] | "..." pattern ;
pattern    = identifier | arrayPattern | objectPattern ;
arrayPattern  = "[" { [ parameter ] "," } [ parameter ] "]" ;
objectPattern = "{" [ member { "," member } [ "," ] ] "}" ;
member     = identifier [ "=" expr ] | fieldName ":" pattern [ "=" expr ] | "..." identifier ;
fieldName  = identifierName | jsString | number | "[" expr "]" ;
object     = "{" [ field { "," field } [ "," ] ] "}" ;
field      = identifier | fieldName ":" expr | "..." expr ;
array      = "[" [ argument { "," argument } [ "," ] ] "]" ;
arguments  = "(" [ argument { "," argument } [ "," ] ] ")" ;
argument   = [ "..." ] expr ;
statement  = binding ";" | expr ";" | seed | function | block | condition | loop | selection
           | "return" [ expr ] ";" | "break" ";" | "continue" ";" ;
seed       = "!seed" [ number | "$" identifier | "$(" expr ")" ] ";" ;
binding    = "const" initialized { "," initialized } | "let" mutable { "," mutable } ;
initialized = pattern "=" expr ;
mutable    = initialized | identifier ;
function   = "function" identifier parameters computationBlock [ ";" ] ;
condition  = "if" "(" expr ")" block [ "else" ( block | condition ) ] ;
loop       = "while" "(" expr ")" block
           | "do" block "while" "(" expr ")" ";"
           | "for" "(" [ binding | expr ] ";" [ expr ] ";" [ expr { "," expr } ] ")" block
           | "for" "(" ( "let" | "const" ) pattern "of" expr ")" block ;
selection  = "switch" "(" expr ")" "{" { label { visual } } "}" ;
label      = "case" expr ":" | "default" ":" ;
```
