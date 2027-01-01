# VELA language specification

**English** · [简体中文](spec_CN.md)

[Execution model](#1-execution-model) · [SVG structure and values](#2-svg-structure-and-values) · [Names and references](#3-names-namespaces-and-references) · [Data and expressions](#4-data-and-expressions) · [Bindings and control flow](#5-bindings-and-control-flow) · [Functions and macros](#6-functions-and-macros) · [Built-in APIs](#7-built-in-apis) · [JavaScript compatibility](#8-javascript-compatibility) · [3D space](#9-3d-space) · [Sound events](#10-sound-events) · [Modules](#11-modules) · [Verification](#12-compile-time-verification) · [Grammar](#appendix-grammar-summary)

The read-only value `time` is the observation time in seconds. See [native frames and revisions](scene.md) for observations at different times and viewports.

## 1 Execution model

The compiler links a project into a reusable program. For scenes, construction binds constants, creative parameters and resources. Observation evaluates properties and bounded structural choices for the current inputs. Dependencies flow through variables, functions, closures and control conditions without annotations.

- The host supplies read-only `time`, `state`, `viewport` and `camera`. The JSON object `state` defaults to an empty object. Missing fields yield `undefined`. Viewport dimensions are device pixels before cropping. They default to the statically readable canvas size or 300 × 150. See section 9 for camera fields.
- The compiler checks names and effects across observation branches. Evaluation still short-circuits. Dynamic functions may use local scratch values. They cannot write external captures or make external calls. Iterate directly over a read-only input array with `for(const p of state.points)`. Other dynamic loops need a proven bound or a finite step budget (`--max-steps`). Exceeding it fails with `E_BUDGET` without truncation. Recursion and collection sizes still require bounds.
- `check` validates the program. `build` stores the reusable program in a `.vprog` file, leaving observation inputs and parameters open. `export` accepts either source or a built program. See [Media export](usage.md#media-export).

Files use UTF-8 and the `.vela` extension. A single leading BOM is allowed. Identifiers and XML names are case-sensitive.

Every file starts with a version declaration such as `vela! 0.9;`. The version consists of two sequences of decimal digits separated by a period. All files follow the current compiler rules. The declared version has no effect on syntax, available features or execution.

```vela
vela! 0.9;
const r=8;
svg! "0 0 100 40" {
  circle! 20 20 $r fill=#197b92;
  text! 40 24 {|VELA|}
}
```

A structured document expands to exactly one `svg` root in the SVG namespace. Processing instructions, XML comments and text containing only spaces, tabs, carriage returns or line feeds may appear outside it.

Alternatively the version may be followed solely by `raw-svg! "entire document";`. It takes a double-quoted or triple-double-quoted string and leaves its contents unparsed.

File scope, ordinary element blocks and macro bodies are visual contexts. They can mix computations with nodes. Function bodies are computation contexts. Branches, loops and inner blocks inherit their context. Only executed visual statements emit nodes. Each iteration and macro call inserts its results at the current position.

Whitespace, `//` line comments and `/* … */` block comments may separate tokens. Source comments emit no XML nodes. Write semicolons explicitly where the grammar requires them. One optional semicolon may follow a function or macro declaration’s closing brace.

## 2 SVG structure and values

### 2.1 Element headers

`tag attr=value;` denotes a leaf. `tag attr=value { … }` contains child nodes. `tag attr=value {|…|}` contains literal text (section 2.3). Element and attribute names follow XML naming rules. Section 2.5 lists the reserved SVG animation elements. At the start of a visual statement, keywords, calls and assignments enter computation syntax. Double-quote ambiguous names, as in `"function" "class"=item;`. A standalone expression may be parenthesized.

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
| `use`, `textPath` | `href` |
| `stop` | `offset stop-color` |
| `linearGradient` | `x1 y1 x2 y2` |
| `radialGradient` | `cx cy r` |

### 2.2 Literals and inserted values

- Bare values contain ASCII letters, digits and `-+_./:#%@` only. `#197b92`, `2.5s` and `http://example.org` pass through verbatim. Quote values beginning with a comment opener or `...`.
- Double-quoted strings use JSON decoding. Triple-double-quoted strings preserve their contents up to the next triple double quote. Both treat `$` literally.
- An insertion occupies a whole value. Write `$name` followed by any number of adjacent `.key` and `[expr]` accesses. `$points[i+1].x` means `$(points[i+1].x)`. Use `$(expr)` for calls, optional chains or arithmetic on the result. The identifier or opening parenthesis immediately follows `$`. A space ends the read, so `$p.x .5` supplies two fields.
- Ordinary fields take strings or finite numbers. Sections 2.4 and 9 describe fields accepting arrays and matrices. Numbers use JavaScript decimal formatting. `r=1+2` emits `1+2` and `r=$(1+2)` emits `3`. Use literals to preserve spellings such as `.10`, `-0.00`, units or path data.
- On `image` and `feImage`, `href=$data` accepts [image bytes](#113-image-bytes) and emits a Base64 data URI. A string `href` passes through unchanged.
- `...` takes the same forms as `$` (`...$pen`, `...$theme.panel`, `...$(expr)`) and spreads a plain object’s own fields into attributes. Keys must be valid QNames. Values follow the insertion rules. To omit a field, remove its key before spreading. `undefined` does not omit it.

In an element or directive header, the compiler evaluates each expression once from left to right, including expressions whose results are later overridden. It captures each static value as it reads the field. Later mutations to an array or object cannot change that value.

Named fields and spreads share the same order. An exact name keeps its first position and takes its value and source location from its last occurrence. For example, `g! ...$({stroke:"red",fill:"none"}) stroke=blue;` emits `<g stroke="blue" fill="none"/>`. Unspecified graphic attributes remain absent.

The compiler checks formats, ranges and cross-field constraints on the final values. Errors involving a whole mesh or its projection can point to the primitive or camera.

Expression errors, budget exhaustion, invalid spreads or names, and invalid SVG insertions still fail even if the field is later overridden. Ordinary SVG attributes require a string or finite number at insertion. Positional conflicts, repeated namespace declarations and different prefixes resolving to the same XML attribute remain errors (section 3).

### 2.3 Text, escaping and special nodes

Write actual characters in text and attributes. The serializer handles XML escaping. Indentation between VELA statements generates no text nodes. Use `characters! " ";` for an explicit space. Mixed content preserves leading and trailing whitespace and the order of all node types.

A **raw text block** `{|…|}` replaces the entire child block of an element. It emits one ordinary `characters!` node, even for an empty body `{||}`. The body preserves all whitespace, quotes, backslashes, comments, braces and dollar signs. VELA performs no interpolation or parsing of the body. XML escaping still applies, so `<circle/>` inside the block is text. Use an ordinary block with `characters! $value;` for computed text or to mix text with child elements.

The first exact `|}` ends the block, even inside a quoted string or comment. To include that sequence, use `{=|…|=}` or `{==|…|==}` and so on. Both delimiters must contain the same number of equals signs with no intervening spaces. Blocks do not nest. Omit the trailing semicolon.

```vela
vela! 0.9;
svg! {
  style! {|.label { fill: navy; }|}
  script! {=|const marker = "|}";|=}
  text! 5 20 "class"=label {
    characters! "Hello ";
    tspan! font-weight=bold {|VELA|}
    characters! "!";
  }
}
```

| Node | Rule |
| --- | --- |
| `characters! value;` | Ordinary text. Outside the root, only XML whitespace is allowed. |
| `cdata! value;` | CDATA must be inside an element and cannot contain `]]>`. |
| `comment! value;` | An XML comment cannot contain `--` or end with `-`. |
| `pi! target value;` | The processing instruction target is a static XML name other than `xml` in any case. Data cannot contain `?>`. |

Structured content uses the XML 1.0 character repertoire. CDATA, comment and processing instruction data cannot contain carriage returns. Elements such as `style` and `script` accept raw text blocks or ordinary blocks containing `text!` or `cdata!`. The browser interprets the resulting CSS or JavaScript.

### 2.4 Animation and arrays

**Values at observation time**

Every expression in a frame sees the same read-only `time` in seconds. One optional file-level `duration! 4s;` sets the default playback duration in positive finite seconds, `s` or `ms`. Duration may depend on instance parameters and is fixed when they bind. Observations can sample any requested time, even outside this range or without a declared duration. Frame rate only determines which times are sampled.

```vela
vela! 0.9;
duration! 4s;
const cycle=timeline(time,{duration:2,loop:true});
const x=keyframes(cycle.progress,[[0,20],[.5,100],[1,20]],{easing:"ease-in-out"});
const pose=translate(x,30)*rotate(360*cycle.progress);
svg! "0 0 120 60" {
  rect! -10 -5 20 10 transform=$pose fill=teal;
}
```

`timeline(source,duration)` is shorthand for `timeline(source,{begin:0,duration,loop:false})`. Source and start are finite seconds and may be negative. The period must be positive and finite. The read-only result holds local seconds `time`, normalized `progress`, zero-based `iteration` and boolean `active`. Before the start the first three are zero. A single cycle is active on `[begin,begin+duration)`, then holds its end time and progress 1. Its iteration stays zero. A loop stays active from its start, increments the iteration and resets time and progress at each cycle boundary. Use `if (cycle.active) { … }` to control visibility.

`keyframes(t,[[stamp,value],…],options?)` takes at least one key. Stamps are finite and nondecreasing in the same coordinate as `t`. Values hold outside the range. At a repeated stamp the preceding interval approaches the first value of the group, then switches immediately to its last value.

- The default `mode:"linear"` interpolates numbers and equal-length numeric vectors componentwise and colors in premultiplied sRGB. Path strings or `Path2D` values interpolate geometric parameters when commands, relative or absolute forms and arc flags match. Other structures switch discretely.
- `easing` applies separately within each nonzero interval. It accepts `"linear"`, `"ease-in"`, `"ease-out"`, `"ease-in-out"`, cubic Bézier controls `[x1,y1,x2,y2]` (both x values in [0,1]) or a pure function. The function returns finite numbers on [0,1] and maps 0 to 0 and 1 to 1.
- `mode:"discrete"` holds each value until the next stamp and disallows `easing`.

**Array attributes**

These SVG fields accept arrays in positional arguments, named attributes and spreads. Compute their current values directly, for example `points=$(keyframes(time,keys))`.

| Element | Field | Input and output |
| --- | --- | --- |
| Any SVG element supporting the attribute | `viewBox` | `[x,y,width,height]` with nonnegative width and height |
| Same | `stroke-dasharray` | Nonnegative lengths, e.g. `[4,2,"1%"]` |
| Same | `transform`, `gradientTransform`, `patternTransform` | `[a,b,c,d,e,f]` or a 2D affine matrix, emitted as `matrix(...)` |
| `text`, `tspan` | `x`, `y`, `dx`, `dy`, `rotate` | Per-character lengths or numeric angles for `rotate`. |
| `feColorMatrix` | `values` | For `type=matrix` or omitted type, use four rows of five numbers or a flat array of 20. `saturate` and `hueRotate` take one number. `luminanceToAlpha` ignores this field. |
| `feConvolveMatrix` | `order`, `kernelMatrix` | `order` specifies width and height. One value means square, default 3×3. Supply a height-by-width array or a flat kernel of equal size. |
| `polygon`, `polyline` | `points` | `[[0,0],[5,8],[10,0]]` or `[0,0,5,8,10,0]` emits `0 0 5 8 10 0`. |

Arrays must be nonempty. Lists join with spaces and filter matrices flatten by row. Numeric fields accept finite numbers or single-number strings. Lengths can include units. Each field snapshots its array at evaluation. Other attributes require explicit formatting.

### 2.5 Delivering animation

An attribute receives a value at the observation time. Use `transform=$(rotate(90*time))` or call a function such as `transform=$(pose(time))`. The compiler rejects callback values and reserved SVG animation elements (`animate` with clock timing, `animateColor`, `animateTransform`, `animateMotion`, `mpath`, `discard`) in structured VELA. Existing animated SVG can be kept as a complete document using `import-svg`.

- For a single SVG frame, select an instant with `export --start`, including `--start 0` for the first frame.
- Omit `--start` for a complete SVG. The compiler prefers exact numeric and rotation tracks. For other motion with a declared duration it evaluates the program at multiple times and emits vector keyframes for changing 2D fields. Compatible geometry interpolates between adjacent samples. A change in path structure cuts only the affected interval. When a neighboring drawing tracks the same vertices, they can keep moving up to the cut. Visibility switches remain discrete. Events shorter than the sample interval can be missed.
- `duration! 4s repeatCount=indefinite;` loops standalone SVG every four seconds. The default plays once and holds the end pose. Observations still use absolute seconds. Unrepresentable motion reports `E_EXPORT_UNSUPPORTED`. MP4 evaluates each requested frame.
- Inside a target element use `animate! cx from=1 to=9 dur=2s begin=click;` or `set! attributeName=fill to=red begin=button.click dur=1s;`. A numeric click animation restores the base value unless you add `fill=freeze`. Event fields are literals. Native scenes and snapshots omit these events and scripts or styles explicitly requiring the SVG 1.1 Script or Animation feature respectively.

## 3 Names, namespaces and references

### 3.1 XML names

Element and attribute names are XML QNames. A prefixed name joins a prefix and local name with one `:`. Equality compares namespace URI and local name. Attributes with the same local name still conflict when two prefixes resolve to the same URI.

All `xmlns` declarations in a header apply to that element and its descendants regardless of field order. The compiler binds all declarations before resolving names. Ordinary unprefixed attributes have no namespace. Positional fields apply only to the corresponding SVG namespace elements.

The root scope predefines `xml`. An unprefixed `svg` root without a default namespace gets `xmlns="http://www.w3.org/2000/svg"`. A prefixed root does not implicitly set the default namespace for children. Prefixes must be bound, at most once per header. `xmlns=""` clears the default. A prefixed binding requires a nonempty URI. XML rules reserve `xml` and `xmlns`.

Macros capture XML scope at declaration. Top-level macros default to SVG. Where call-site bindings differ, expanded nodes add local declarations to retain original prefixes. Attribute spread keys resolve in the consuming element header.

### 3.2 IDs and local references

A `g` gives its children local coordinates and a shared transform. Naming it also scopes their IDs. A macro can draw `circle 0 0 6 id=hub;` in both `g id=rear` and `g id=front`. In the rear group, `#hub` refers to the local circle. From outside, use `#rear.hub`, `@rear.hub` in claims and `--id rear.hub` in `locate`. The repeated ID becomes `rear--hub` in SVG. A globally unique ID keeps its spelling, even inside a named group. Local references and style selectors follow renamed IDs. See [Relay](../examples/verification/relay.vela).

References search the nearest named group, then its ancestors and the root. An unqualified name elsewhere must be unique. A literal ID takes precedence over a dotted path at the same level. Anonymous groups share the enclosing ID scope. A macro expands into the caller’s scope.

The compiler registers `id` and `xml:id` and recognizes `href="#id"`, `xlink:href`, `url(#id)` in common paint attributes and styles, and common SMIL time references in SVG `begin` and `end`. Forward references stay pending until defined. Duplicate IDs and unresolved references are reported at document completion. View specifications such as `#svgView(viewBox(0,0,50,50))` need no matching ID. Static checks neither load external resources nor infer references built by scripts.

## 4 Data and expressions

### 4.1 Primitive values

- Numbers use IEEE 754 binary64. Literals support decimal and scientific notation, `0x`, `0b`, `0o` and single underscores between digits, as in `0xff_80_00`. Computations may use `NaN`, `Infinity` and `-Infinity`. `0.1+0.2` converts to `"0.30000000000000004"`.
- Time literals in expressions evaluate to seconds. Append lowercase `s` or `ms` directly to a decimal number. The result must be finite. For example, `pulse(4.8s)` passes the number `4.8` and `1s + 250ms` gives `1.25`. Bare SVG fields such as `dur=250ms` and strings such as `"250ms"` keep their spelling.
- In expressions, decimal literals can take an adjacent `hz`, `amp` or `db` suffix, case-insensitive, without imports. The result is a number. `440hz` is 440 and `.5amp` is 0.5. The `db` suffix converts a signed decibel level to linear gain. `-6db` equals `10**(-6/20)`, about 0.501. `-(6db)` negates the gain and `1-6db` is subtraction. The literal and result must be finite. Strings and bare SVG fields keep their original text.
- Expression strings use single or double quotes with common escapes, `\xHH`, `\uHHHH` and `\u{codepoint}`. Backtick templates may span lines and interpolate `${expr}`. String `length`, indices, slices and match positions count UTF-16 code units. Out-of-bounds reads return `undefined`. Iteration uses Unicode code points, so `"a😀".length` is 3 and `Array.from("a😀").length` is 2.
- Booleans are `true` and `false`. `null` and `undefined` are distinct nullish values. Both, along with `false`, either signed zero, `NaN` and the empty string, are falsy. All other values, including empty arrays and objects, are truthy.
- Strict equality requires equal types. Objects, arrays, collections and functions compare by reference. `NaN` is unequal to itself and the signed zeros are equal. `includes`, Map keys and Set values use SameValueZero, which also treats two `NaN` values as equal.

#### Object identity

`&obj` returns an immutable logical identity for objects, arrays, typed arrays, closures, fragments, primitive constructors' results and library objects. Aliases share an identity. Editing fields preserves it. Separate constructions with equal content have distinct identities. Scalars have no identity. Pass identities as values and compare them with `==` and `!=`. Arithmetic and direct SVG attribute conversion are errors. `(&obj).child("1")` differs from `(&obj).child(1)`. A child takes a string or a safe integer. Infix `&` and `&&` keep their meanings.

Within one linked program, call path, construction site and occurrence determine automatic identities. Observations in any order agree for stable structure. A rebuild or reload can create new identities. Rebuilding a list in a new order associates automatic identities with construction positions. To follow data across reordering, derive from a stable parent, for example `const id=(&catalog).child(item.code);`.

### 4.2 Arrays and objects

Arrays `[a,b]` are dense, zero-based and contain `xs.length` items. Writes may replace an item or append at exactly the current length. Out-of-bounds reads return `undefined`. Array literals cannot contain holes. Skipping indices, writing negative indices or `length`, adding named fields and creating holes with `delete` are forbidden. In-place methods such as `splice` shift later items on removal.

Plain objects hold data fields with string keys. Read or write with `o.name` or `o["stroke-width"]`. Missing fields give `undefined`. Literals accept identifiers, strings, numbers, computed names `[expr]` and shorthand `{x}`. Each key evaluates and converts to a string before its value evaluates. Later fields override earlier ones. `__proto__` is forbidden.

Enumeration starts with canonical array-index keys (decimal 0–4294967294 without redundant leading zeros) in ascending numeric order. Remaining string keys follow first insertion order. `Object.keys` and similar methods return string keys.

`[...xs,x]` consumes iterable values in order. `{...base,[key]:value}` copies own enumerable fields and overrides matching keys. Both spreads are shallow, sharing nested references. Object spread ignores nullish values and uses index keys for ordinary arrays, typed arrays and strings. Read Map and Set contents through iteration.

### 4.3 Collections and iteration

`new Map(pairs)` stores values by key. `new Set(values)` keeps distinct values. Both iterate in insertion order. Updating a key retains its position. Deleting and adding again moves it to the end. Iteration and `forEach` skip entries deleted before their turn and visit entries added before completion.

`for...of`, array destructuring, array spread, argument spread and iterable APIs consume the following built-ins.

| Input | Values in order |
| --- | --- |
| Array | Values from index 0, reading the current length and item at each step |
| [Typed array](#114-typed-arrays) | Numbers in index order |
| String | One string per Unicode code point |
| Map | `[key,value]` |
| Set | Distinct values |
| Built-in iterator | Remaining items from the current position, with no restart after exhaustion |

### 4.4 Operators and evaluation order

| Highest precedence first | Operators |
| --- | --- |
| Access, calls, postfix updates | `.key`, `[expr]`, `(args)`, `?.key`, `?.[expr]`, `?.(args)`, `++`, `--` |
| Prefix | `&`, `typeof`, `!`, `~`, `+`, `-`, `++`, `--` |
| Exponentiation | `**` associates right. Parenthesize a unary expression on the left. |
| Multiplication, division and remainder | `* / %` |
| Addition, subtraction and concatenation | `+ -` |
| Shifts | `<< >> >>>` |
| Relational | `< <= > >=` |
| Equality | `=== !== !=`, `==` for identities |
| Bitwise AND, XOR and OR | `&` binds tighter than `^`, which binds tighter than `\|` |
| Short-circuit | `&&` binds tighter than `\|\|`. Parenthesize combinations of `??` with either. |
| Conditional | `condition ? yes : no` |
| Assignment | `= += -= *= /= %= **= <<= >>= >>>= &= ^= \|= &&= \|\|= ??=`, right-associative |

Bitwise operations truncate operands to 32 bits. Shifts use only the low five bits of the count. `>>>` shifts right unsigned. On `null` or `undefined`, `?.` skips the rest of an unbroken chain, including index and argument evaluation, returning `undefined`. Parentheses can end the chain. `??` evaluates the right operand only for a nullish left operand, preserving `0`, `false` and empty strings. Logical assignments write only when the corresponding operator evaluates the right side.

`typeof expr` returns `"undefined"`, `"boolean"`, `"number"`, `"string"`, `"function"` or `"object"`. For `null`, ordinary and typed arrays, collections, matrices, path objects, `Bytes`, `Math` and `JSON`, `typeof` returns `"object"`. Applying `typeof` to an undeclared identifier yields `"undefined"`. A declared but uninitialized binding raises `E_UNINITIALIZED`. Errors in member access and calls propagate normally. Macros cannot be values.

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

A branch or loop body can be a single statement or a block. Examples include `if (x) continue;` inside a loop and `for (const p of points) circle $p.x $p.y 4;` in a drawing. Use braces for multiple statements and for declarations (`let`, `const`, functions and macros). An `else` binds to the nearest unmatched `if`.

`while` tests first. `do { … } while (test);` runs once before testing. Ordinary `for` runs initialization, test, body and update. An omitted test is true. Comma-separated updates run left to right, as in `for(let i=0,j=n-1;i<j;i++,j--){…}`. `for...of` requires one declaration pattern without an initializer and binds each item to it. Each iteration gets distinct `for` loop `let` variables and `for...of` bindings, so closures capture iteration-specific values.

`switch` tests cases in order by strict equality. Execution falls through from a match until a jump or block end. If no case matches, it starts at the optional single `default`. All clauses share one block scope.

`break` exits the nearest loop or `switch`. `continue` advances the nearest loop to its update, next item or test. Neither can cross a function or macro boundary.

### 5.4 Random sequences

Fixed construction shares one pseudorandom sequence in execution order. Branches, short-circuit operands and loop iterations controlled by observation inputs use child streams identified by call site and instance. Leaving them restores the enclosing sequence. Only actual calls to `Math.random()` draw values. Repeating or reordering observations never advances the sequence.

- `seed! 42;` restarts the sequence at seed 42. An inserted seed such as `seed! $config.seed;` or `seed! $(expr);` is evaluated in the current state before restarting. The seed must be an integer from 0 to 9007199254740991.
- `seed!;` returns to the initial seed. A caller-provided seed takes priority for this initial value. Otherwise the first explicit `seed!` before the first draw sets it. If neither exists, each independent compilation chooses a fresh 53-bit seed on its first draw. Replays of that prepared program share the seed, including across frames. Pass the recorded seed to reproduce a run. An explicit zero is valid.
- `seed!` is a compile-time statement allowed at top level and inside elements, functions and macros. It emits no XML. The reset persists outside the block, within the current [waveform event](#102-waveform-sampling) if sampling. Equal algorithms and seeds produce equal sequences. Resetting never refunds budget.

In these two rows of dots, corresponding x coordinates and radii match because each macro call starts at the same position in the sequence.

```vela
vela! 0.9;
macro row(y) {
  seed! 42;
  for (let i=0;i<8;i++) {
    const x=10+i*20+Math.random()*6,r=2+Math.random()*5;
    circle! $x $y $r fill=#197b92;
  }
}
svg! "0 0 166 60" { row(15); row(45); }
```

## 6 Functions and macros

Functions compute and return data, including other functions. They can take functions as arguments. Callbacks follow the same rules. Even `forEach` callbacks cannot directly emit nodes or sound events. Invoke a macro as a statement in a visual context to expand zero or more nodes in place or emit only sound events. Macros can take functions, compose and recurse. They must be declared before execution reaches the call and cannot be passed as values.

```vela
vela! 0.9;
const ink={stroke:"#145764","stroke-width":2};
function angle(i,n) { return i*360/n; }
macro ticks(n) {
  for (let i=0;i<n;i++) {
    line! 0 90 0 $(i%5===0?78:85) ...$ink transform=$(`rotate(${angle(i,n)})`);
  }
}
svg! "-100 -100 200 200" { ticks(60); }
```

Functions may be declarations, expressions or arrows, e.g. `function(x){return x*x;}`, `x=>x*x` and `(x,i)=>{return x+i;}`. Closures read the current values of bindings in their definition environment. A function’s return expression must begin on the same line as `return`. A final expression without a semicolon also returns its value. Otherwise the result is `undefined`. A macro may exit early only with `return;`.

Function, method and macro arguments each evaluate once from left to right. `f(0,...xs,1,...ys)` consumes each spread as it is encountered. Calls bind parameters independently.

Parameters and destructuring patterns initialize left to right. Defaults evaluate only for missing or `undefined` values and can read initialized parameters. `null`, `false` and `0` pass through unchanged. `...rest` collects remaining arguments or iterated items in an array, or remaining fields in object patterns. A rest element must be last with no default or trailing comma.

```vela
vela! 0.9;
macro dots({r=3,...attrs}={},...points) {
  for (const [x,y] of points) {
    circle! $x $y $r ...$attrs;
  }
}
svg! "0 0 60 60" {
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
| `sampleRate` | Read-only global Number giving the [audio sample rate](#102-waveform-sampling) in Hz |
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
vela! 0.9;
const xs=[4,255,128];
const hex=x=>x.toString(16).padStart(2,"0");
const fill="#"+xs.map(hex).join("");
svg! "0 0 100 100" {
  circle! 50 50 $(Math.max(...xs)/6) fill=$fill;
}
```

The circle has radius `42.5` and fill `#04ff80`. `padStart` adds a leading zero to channels below 16.

### 7.3 Creating, reading and modifying arrays

Only methods marked in-place modify the source array themselves. New arrays retain references to contained objects.

| Call | Behavior and result |
| --- | --- |
| `Array.from(source[,fn])` | Consume an iterable or read an array-like object by `length` and numeric keys, using `undefined` for missing items. Optionally map with `fn(value,index)`. Nullish sources raise an error. |
| `Array.isArray(x)` | True only for ordinary arrays. Typed arrays, array-like objects and iterators return false. |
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
vela! 0.9;
const upper=[[4,18],[32,4],[60,12]];
const lower=[[4,28],[32,14],[60,22]];
const boundary=upper.concat(lower.toReversed());
svg! "0 0 64 32" {
  polygon! $(boundary.map(p=>p.join(",")).join(" ")) fill=#197b92;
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
vela! 0.9;
const key="stroke-width";
const options={fill:"navy",stroke:undefined,[key]:2};
const attrs=Object.fromEntries(
  Object.entries(options).filter(([,v])=>v!==undefined)
);
const points=[10,30,50].flatMap(x=>[10,30].map(y=>[x,y]));
svg! "0 0 60 40" {
  for (const [i,[x,y]] of points.entries()) {
    circle! $x $y $(3+i) ...$attrs;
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
vela! 0.9;
const colors=new Map(Object.entries({sea:"#197b92",sun:"#ffb247"}));
const bands=new Set(["sea","sun","sea"]);
svg! "0 0 120 40" {
  let x=0;
  for (const band of bands) {
    rect! $x 0 60 40 fill=$(colors.get(band)??"gray");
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

`translate(x,y=0)`, `rotate(angle[,cx,cy])` and `scale(x,y=x)` return immutable 2D matrices. Rotation uses degrees about the origin or the given center. Products act right to left, so `translate(10,20)*rotate(90)*[1,2]` gives `[8,21]`.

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

Inputs and results must be finite. Matrix operations return new values. When used as transforms, 2D matrices require a final row of `[0,0,1]` and 3D matrices must meet the invertible affine conditions of section 9.3. A transposed translation matrix can be used in further calculations but cannot act directly as an affine transform.

This example rotates local geometry 90° then translates it to `(40,20)`. The center of the circle coincides with the line endpoint.

```vela
vela! 0.9;
const move=matrix([1,0,0,1,40,20]);
const turn=matrix([0,1,-1,0,0,0]);
const pose=move*turn;
const [x,y]=pose*[12,0];
svg! "0 0 80 48" {
  line! 0 0 12 0 transform=$pose stroke=navy;
  circle! $x $y 3 fill=teal;
}
```

Inside the canvas, `getLocalMatrix()` returns the current element’s transform or identity. `getCTM()` returns the cumulative transform from that element into canvas or 3D world coordinates. During header evaluation both query the parent. The element itself participates after entering its child block. Macros query the hierarchy at the call site.

- 2D queries compose SVG `transform` attributes only, excluding CSS, viewport layout, and screen coordinates. 2D texture content has an independent coordinate system.
- 3D queries include transforms in the current space. Project a local point with `d3.project(view,[1,2,3])`.
- Both queries read the already evaluated transforms at the current observation. Reading a transform never re-evaluates its parent expression.

### 7.9 Path length and sampling by distance

`new Path2D(d)` snapshots an SVG path string or an array of commands such as `[{type:"M",values:[0,0]},…]`. It supports M L H V C S Q T A Z and their relative forms. Length queries build a shared index on first use. Use the object directly in `path $p` or as a value in `keyframes`.

- `p.getPathData()` returns a fresh command array. It preserves relative commands and subpaths and expands implicit repetitions. Edit the copy and pass it to `new Path2D(data)`.
- `p.mapPoints((x,y)=>[x,y+2])` maps absolute endpoints and control points into a new path. It expands H/V to L and S/T to C/Q before mapping and preserves M/Z. Return two finite numbers. For arcs (A), edit the command array to handle radii and flags explicitly.
- `p.getTotalLength()` returns total local length, including closing edges and excluding moves. Curves use numerical integration. `pathLength`, stroke and external transforms have no effect.
- `p.getPointAtLength(s)` returns `{x,y}` at distance s along the path. Finite distances clamp to [0,total length]. Zero selects the first move point. A positive distance exactly on a subpath boundary selects the preceding endpoint. Empty paths have length zero and reject point queries.

The dots below are equally spaced by arc length. A rectangle moves along the same path.

```vela
vela! 0.9;
duration! 3s;
const d="M10 60 C50 -10 110 110 150 40";
const curve=new Path2D(d), length=curve.getTotalLength();
function pose(t) {
  const {x,y}=curve.getPointAtLength(t*length);
  return [1,0,0,1,x,y];
}
svg! $([0,0,160,100]) {
  path! $d fill=none stroke=teal stroke-dasharray=$([4,2]);
  for(let i=0;i<=10;i++) {
    circle! 0 0 2 fill=teal transform=$(pose(i/10));
  }
  rect! -4 -4 8 8 fill=coral transform=$(pose(timeline(time,3).progress));
}
```

## 8 JavaScript compatibility

The preceding sections define the syntax and built-ins available at compile time. The table lists common differences from JavaScript. Literal scripts embedded in SVG still run in the browser's JavaScript environment.

| JavaScript feature | Compile-time behavior and alternatives in VELA |
| --- | --- |
| `var`, automatic semicolon insertion | Use `let`, `const` and explicit semicolons, as in `const x=10,y=20;`. |
| `for...in` | Iterate over objects with `for (const [k,v] of Object.entries(o)) { … }`. |
| Loose equality, `instanceof` | Use `===`, `!==`, `Array.isArray`, `Number.isFinite` and related operations. Read optional settings with expressions such as `theme?.stroke?.width??2`. |
| BigInt, sparse arrays, `delete` operator | Section 4 defines numbers and arrays. Collections support `delete(k)`. |
| Classes, `this`, accessors, prototypes, custom constructors | Use plain objects and closures. Only direct construction of the built-in Map, Set and Path2D types supports `new`. |
| `Symbol.iterator`, generators, custom iteration protocols | Only the built-in iterables and iterators in section 4 work. A plain object with a `next` field is not iterable. |
| `thisArg`, macros as callbacks | Pass data through arguments or closures. To emit nodes, call a macro from a `for...of` loop in a visual block. |
| Regular expressions | `split`, `replace` and `replaceAll` match literal strings. |
| `try/catch`, `throw`, `async/await` | No equivalent syntax. The caller handles compiler diagnostics. |
| `Date`, `eval`, the DOM, file and network APIs | No such globals in VELA. `std:image` can read project images and `std:audio` can read WAV recordings. |

## 9 3D space

Import `std:3d` to construct geometry records and project them into an ordinary fragment. The core language treats this namespace like any other imported library.

### 9.1 Scope and inheritance

A scene takes an explicit camera and an ordered array of children. A group can emit the resulting fragment. Reuse a view by passing it again or derive a new view with an object spread. A previous submission never selects the next camera.

```vela
vela! 0.9;
import * as d3 from "std:3d";
const view={eye:[0,0,10],fx:100,fy:100,cx:50,cy:50};
svg! "0 0 100 100" {
  d3.scene! camera=$view {
    d3.point! $({x:1,y:0,z:0,r:3,fill:"red"});
    d3.point! $({x:-1,y:1,z:0,r:3,fill:"blue"});
  }
}
```

### 9.2 Coordinates, extrinsics and intrinsics

World coordinates are right-handed with Y pointing up. Spatial values must be finite numbers with absolute value at most `1e24`. Lengths are unitless. Numeric and vector arguments accept insertions (section 2.2). Vectors accept arrays or strings with whitespace or commas between components.

The default camera sits at `(0,0,10)`, looks at the origin and has a vertical field of view of 60°. For a root `viewBox` of `x y W H`, the default principal point is `(x + W/2, y + H/2)` and the default perspective focal lengths are `fx = fy = H / (2 tan 30°)`. Without a `viewBox`, the origin is `(0,0)` and width and height come from unitless or px dimensions. Missing dimensions default independently to 300 and 150 for computing intrinsics. Inferred dimensions neither appear in the SVG nor add clipping boundaries.

| Camera fields | Meaning |
| --- | --- |
| `eye, target, up, near, far` | Camera position E and target T. Defaults are `up="0 1 0"`, `near=0.01` and `far=1e9`. E and T must differ. The up vector must be nonzero and nonparallel to the viewing direction. Require `1e-15 ≤ near < far`. |
| `fx, fy, cx, cy` | Pinhole perspective. `fx fy` are positive focal lengths and `cx cy` is the principal point, all in root canvas user units. An explicit `perspective` may precede the arguments. |
| `mode:"ortho"` | Orthographic projection. Positive fx and fy set canvas units per world unit. |
| `light, ambient` | Nonzero world direction from the surface toward the light. The ambient fraction ranges from 0 to 1. |
| `orbit` | Rotate the camera by the given angle in degrees around the up axis through T, following the right-hand rule. |

Let `F = normalize(T − E)`, `R = normalize(F × up)` and `U = R × F`. For world point P, take the dot products of `P − E` with R, U and F to get X, Y and D. Forward depth D is positive. Set `k = 1/D` for perspective or `k = 1` for orthographic projection. The image coordinates are `u = cx + fx·X·k` and `v = cy − fy·Y·k`. The vertical flip matches SVG coordinates.

Lines and faces are clipped in camera coordinates before perspective division. Clipping includes the near and far planes and the four sides of the root `viewBox`. Without a `viewBox`, explicit numeric or px dimensions provide bounds. If neither is available, only the near and far planes apply. Output coordinates have at most six decimal places. Segments of zero projected length and faces of zero projected area are discarded.

### 9.3 Geometry, transforms and styles

Use the following field names in geometry records. Set `kind` to the primitive name or use a builder such as `d3.point(p)`.

| Primitive | Record fields | Meaning |
| --- | --- | --- |
| `line` | `x1 y1 z1 x2 y2 z2` | Two endpoints |
| `polyline`, `polygon` | `points` | Array of XYZ triples, flat sequence of numbers or coordinate string. Polylines may be nonplanar. Polygons close automatically. |
| `mesh` | `vertices faces` | XYZ points and an array of faces with zero-based indices. See section 9.4. With `uv`, a child block contains 2D SVG as described in section 9.8. |
| `rect` | `x y z width height` | Rectangle in the local XY plane extending along positive X and Y. Width and height must be positive. |
| `plane` | `x y z width height` | Opaque rectangle with the same geometry as `rect`. Its child block contains 2D SVG. See section 9.7. |
| `circle`, `ellipse` | `cx cy cz r`, `cx cy cz rx ry` | Circle or ellipse in the local XY plane with positive radii. Analytic projection takes precedence by default. An explicit integer `segments` from 3 to 4096 gives a polygon with vertices at equal angular intervals. |
| `point` | `x y z` | Marker centered on the projected point. `r` is a positive canvas radius and defaults to 2. |
| `text` | `x y z` | Screen-facing label with font size in canvas units. Use a raw text block or an ordinary block with computation and `text!`. |

Groups and primitives accept transforms such as `transform="translate(1 2 0) rotateY(35) scale(2)"`. Supported operations are `translate(x y z)`, `rotateX(deg)`, `rotateY(deg)`, `rotateZ(deg)` and nonzero `scale(s)` or `scale(sx sy sz)`. Angles are in degrees. Transforms apply from right to left, with child transforms before parent transforms. The projected output omits the 3D transform string.

A 3D `transform` also accepts a column-major array of 16 numbers, a 3D matrix object or `matrix3d(...)` in a transform list. The matrix must be invertible with last row `0 0 0 1`. The camera and intrinsics determine perspective. 3D transforms may include shear and reflection.

To share styles or a transform, spread the shared record into each child. See [Orbit](../examples/orbit.vela).

#### Projecting circles and ellipses

Both orthographic and perspective projections support analytic ellipses. Projection uses the transformed center and both semiaxes, accounting for perspective shifts on tilted planes. Complete static outlines can emit SVG `circle` or `ellipse` elements directly. Shapes that reference paint servers such as gradients use elliptical arc commands `A` in a path to preserve paint coordinates.

Stroke-only circles and ellipses can intersect the view frustum, occluding faces and depth intersection lines. The compiler emits elliptical arcs over visible angular intervals. Each visible outline starts a new subpath. Clipping lines and occlusion boundaries receive no stroke.

The following cases fall back to a 64-segment polygon.

- The projection degenerates, crosses the camera plane, becomes numerically unstable or has a semiminor axis that rounds to zero at output precision.
- A filled face needs clipping or its projected bounding box intersects another primitive in the same space. Drawing and visibility use the same vertices.
- Dashes, a primitive's `class` or a root `svg` with `class` or `style` require the original polyline start and styling.

### 9.4 Mesh visibility and lighting

```vela
vela! 0.9;
import * as d3 from "std:3d";
svg! "0 0 300 240" {
  const view={eye:[4,3,8],fx:360,fy:360,light:[1,3,2],ambient:.35};
  d3.scene! camera=$view {
    emit! $(d3.mesh(d3.box(2,2,2),{fill:"#197b92",stroke:"white"}));
  }
}
```

A `mesh` can mix ordinary arrays with [typed arrays](#114-typed-arrays). Use floats for `vertices` (XYZ triples) and `uv` (one pair per vertex). Use unsigned indices for `faces` (three per triangle), `edges` (pairs) and `groups` (one per face).

Each face needs at least three distinct valid integer indices. Do not repeat the first index at the end. Occluding faces must be planar convex polygons. A mesh may be concave, open, perforated or intersect other meshes. Triangulate individual concave faces and nonplanar quads first.

By default strokes cover every face edge, including triangulation diagonals. Use `edges` to select edges explicitly. Each pair must connect adjacent vertices of a face in `faces`, including the last and first vertices. An undirected edge with shared indices is drawn once. `edges` has no effect on faces or occlusion. For example, `mesh $V $([[0,1,2],[0,2,3]]) edges=$([[0,1],[1,2],[2,3],[3,0]]) stroke=navy;` strokes only the perimeter, omitting diagonal `[0,2]`.

| `mesh` mode | Visible result |
| --- | --- |
| `mode=solid` (default) | Draws visible fills and explicit strokes. Untextured faces default to black. `fill=none` preserves occlusion and renders a wireframe with hidden lines removed. |
| `mode=hidden` | Suppresses fills while preserving occlusion. Draws visible edges only by default, with `stroke=currentColor`. |
| `mode=wireframe` | Ignores this mesh's faces and draws only its edges. Other occluders in the same block may still hide edges. |

With `fill=none`, `rect`, `polygon`, `circle` and `ellipse` draw outlines only and do not occlude other primitives. Occluding faces are double-sided and opaque. Translucent blending is unsupported. Stylesheets, gradient opacity and later scripts have no effect on compile-time depth. A single directional `light` requires a `#rgb` or `#rrggbb` base color. Vertex winding after transformation determines the unit normal N. Normalize the light direction to L, multiply each RGB component by `ambient + (1 − ambient)·max(0, N·L)` and round. Reversing the winding changes brightness without culling the face.

Visibility is resolved per segment and face over regions of projected overlap. Perspective uses `1/D` and orthographic projection uses `−D`. Larger values are closer to the viewer. Both interpolate linearly in the image plane. Intersections split geometry and hidden fragments are removed. Later faces win coplanar overlaps. Auxiliary edges from splitting receive no stroke. Fills of the same color on one primitive may merge along shared edges. Each texture triangle keeps its own mapping. Drawing proceeds from fills and shadows to hidden lines, visible lines, then markers and text with visible anchors. Line visibility uses centerlines. The anchor determines visibility for an entire marker or label. Separate spaces composite in 2D drawing order.

#### Contours and hidden lines

`contours`, `creaseAngle` and `hiddenStyle` apply only to `solid` and `hidden` meshes. These attributes, `lights`, materials and planar shadows work without importing a standard module.

`contours` selects the union of the following categories among stroke candidates. Supply a nonempty whitespace-separated string such as `contours="silhouette crease"` or an array of strings. Omitting it keeps all candidate edges. A textured mesh may duplicate vertices on opposite sides of a seam. Classification treats vertices at exactly the same position as one point while keeping their texture coordinates independent.

| Category | Selected edges |
| --- | --- |
| `border` | Open boundaries belonging to a single face |
| `silhouette` | Open boundaries and view-dependent silhouettes where adjacent faces project to the same side of the edge |
| `crease` | Edges where the angle between adjacent faces reaches `creaseAngle`. Flat coplanar edges are excluded. The threshold defaults to 30°, accepts 0° through 180° and requires `crease`. |
| `material` | Edges where adjacent faces have different `groups` indices. Lighting differences do not create material boundaries. |

Set `hiddenStyle` to also draw the occluded portions of candidate edges, as in `hiddenStyle=$({stroke:"#678","stroke-dasharray":[3,2],"stroke-opacity":.4})`. Its fields override the original stroke style. Supported fields are `stroke`, `stroke-width`, `stroke-dasharray`, `stroke-dashoffset`, `stroke-opacity`, `stroke-linecap`, `stroke-linejoin`, `opacity`, `class`, `color` and `vector-effect`. With contours or hidden lines enabled, an unspecified `stroke` defaults to `currentColor`.

#### Lights, materials and shadows

`lights` accepts an array of light objects. Each object requires `type` and may specify `color` (default `"#fff"`) and nonnegative `intensity` (default 1). Light and material colors use `#rgb` or `#rrggbb`.

| `type` | Fields and effect |
| --- | --- |
| `"ambient"` | Illuminates faces uniformly in all orientations. |
| `"directional"` | `direction` is a nonzero world vector pointing toward the light. |
| `"point"` | `position` gives world coordinates. At distance d, intensity scales by `max(1,d)` raised to `−decay`. `decay` is nonnegative and defaults to 0. A light at the face center is skipped. |

A filled face can specify `material` as a color string or an object. `fill` defaults to the primitive's base color. `specular` gives a highlight color or a white highlight intensity from 0 to 1, defaulting to 0. `shininess` is a positive specular exponent, defaulting to 32. `emissive` gives the emission color and defaults to black.

Each face is shaded using its transformed normal. The face center is the mean of its vertices or the center of an analytic circle or ellipse. Ambient, diffuse and specular contributions accumulate per RGB component across lights. Lit faces facing the camera use the half vector H, the normalized sum of the unit vectors toward the light and the camera. The specular factor is `max(0,N·H)` raised to `shininess`. Emission is added last and the result clamped to 0 through 255. Omitting lights retains the base color plus emission. Explicit `lights=$([])` leaves only emission.

A `mesh` can supply a nonempty `materials` array in place of `material`. A single material applies to every face. With multiple materials, `groups` selects a material per face. Without `groups`, supply one material per face in face order. `groups` must have one entry per face. Each entry is a zero-based nonnegative safe integer (at most 2⁵³−1) and must be in range when selecting among multiple materials. Triangles created by texture subdivision inherit the original face's group.

`castShadow` and `receiveShadow` are booleans that default to `false`. With `castShadow=true`, occluding faces cast shadows. A receiver with `receiveShadow=true` must be a filled `rect`, `polygon`, `plane` or a single-face untextured `solid` mesh. If there are receivers, each observation needs a directional or point light. Primitives do not cast shadows on themselves. Shadows on the same receiver are combined, clipped to its visible region and painted once in black at 0.25 opacity.

```vela
vela! 0.9;
import * as d3 from "std:3d";
const lights=[{type:"ambient",intensity:.3},{type:"directional",direction:[1,3,2]}];
svg! "0 0 300 240" {
  const view={eye:[4,3,8],lights};
  const metal={fill:"#567dff",specular:.5,shininess:12};
  emit! $(d3.scene(view,[d3.mesh(d3.box(2,2,2),{material:metal})]));
}
```

#### Simplifying visible paths

3D polygons allow consecutive duplicate coordinates and a repeated closing point. At least three vertices must remain after deduplication. Indexed meshes still require distinct indices within each face.

After clipping and visibility resolution, the compiler removes consecutive duplicate points and collinear points lying between their neighbors on the same visible path. It keeps reversals and endpoints of visible intervals. Closed fill contours also check for collinearity across the closing edge. Ordinary 2D SVG paths are unaffected.

Within one mesh, visible edges can join only at shared original vertex indices. Endpoints created by clipping and occlusion cannot join. By default, solid strokes merge only along consecutive collinear edges. With `stroke-linecap=round` and `stroke-linejoin` omitted or set to `round`, corners may join with round joins. Dashed strokes, primitives with a class and scenes with `class` or `style` on the root `svg` keep individual mesh edges.

#### Visible regions and clipId

Set `clipId` on a filled `rect`, `polygon`, `circle`, `ellipse`, `plane` or `mode=solid` mesh to export the primitive's visible region as an SVG `clipPath` after occlusion. The primitive still draws normally. The value is a nonempty ID without whitespace or a leading `#` and follows the reference rules in section 3.2.

The clip region updates in root canvas coordinates as the primitive and occluders move. It combines visible face fills, preserves holes and ignores strokes, opacity and texture content. A fully occluded primitive has an empty region. Applying `clip-path="url(#...)"` to 2D content preserves that content's own coordinates. For patterns that follow a curved surface, see [mesh textures](#98-mesh-textures).

```vela
vela! 0.9;
import * as d3 from "std:3d";
duration! 2s;
svg! "0 0 300 240" {
  const shape=d3.mesh(d3.box(2,2,2),{fill:"#246",clipId:"post"});
  emit! $(d3.scene({mode:"ortho",fx:48,fy:48,orbit:45*time},[shape]));
  line! 0 $(100+20*time) 300 $(100+20*time) clip-path="url(#post)" stroke=white;
}
```

### 9.5 3D motion

Use a new view for each observation. For a 90 degree turn per second, set `orbit:90*time`.

```vela
vela! 0.9;
import * as d3 from "std:3d";
duration! 4s;
svg! "0 0 300 240" {
  const view={eye:[4,3,8],orbit:90*time};
  emit! $(d3.scene(view,[d3.box(2,2,2)]));
}
```

### 9.6 Compile-time projection queries

Use `d3.project(view,P)` to project a world point into canvas coordinates. Supply the eye and lens explicitly, including any rotation of the eye.

- If depth D is below the near distance or above the far distance, the result is `null`. Both boundary planes are included.
- Otherwise the result is `[u,v,sx,depth,sy,inView]`. `depth` is D and `sx=fx·k` and `sy=fy·k` are horizontal and vertical camera projection scales. The result retains computational precision.
- Beyond a canvas side, the query still returns projected coordinates with `inView` set to `false`. This flag checks only the view frustum. It cannot detect mesh occlusion.

```vela
vela! 0.9;
import * as d3 from "std:3d";
svg! "0 0 300 240" {
  const view={eye:[0,4,8],fx:240,fy:240};
  const p=d3.project(view,[2,0,0]);
  if(p && p[5]) { circle! $(p[0]) $(p[1]) 3; }
}
```

### 9.7 2D SVG on a plane

Plane texture migration requires a public way to bind a 2D fragment. Treat scenes using this feature as pending until the provider can reproduce the following behavior.

The backing defaults to white and rejects `fill=none`. Directional lighting affects only the backing. The pattern keeps its colors and transparent areas reveal the backing. The entire rectangle participates in depth testing. Pattern and backing share a visibility boundary that clips projected content.

Orthographic projection and planes at constant depth use one affine transform. Tilted planes in perspective use a piecewise affine approximation. Positive `tolerance` controls within-piece geometric mapping error in root canvas units and defaults to 0.75. It places no bound on browser antialiasing or blending across edges. Smaller values increase the triangle count and SVG size.

### 9.8 Mesh textures

Mesh texture migration has the same dependency. The following requirements apply to UV coordinates and texture mapping.

- `uv` gives coordinate pairs in vertex order as `[[u,v],…]`, a flat array or a coordinate string. Each vertex needs exactly one pair with both components in [0,1]. To use different UVs at the same position on opposite sides of a seam, duplicate the vertex and index each copy separately.
- The texture `viewBox` defaults to `0 0 1 1`. With `viewBox="x y w h"`, `[u,v]` maps to `(x+u*w, y+v*h)` in the pattern. `[0,0]` is the upper left and `[1,1]` the lower right.
- Each face splits into a triangle fan in index order starting at the first vertex. New internal diagonals receive no stroke. Mirrored mappings are allowed. UV triangles must be nondegenerate. Each triangle displays its pattern only on its visible portion.

## 10 Sound events

Use `pcm(duration,wave,channels=1,begin=0)` from `std:audio` to adapt a waveform. Use `sound! $source track=$i begin=$at;` to select a track and start time.

For adjacent events, evaluate the onset once and pass it to both calls. With `const at=5ms; sound! $(pcm(5ms,s=>.5,begin:at)) begin=$at;` at 44100 Hz, the adapter creates 220 frames from absolute boundaries 221 and 441. It computes `Q(begin+duration)-Q(begin)`, where Q rounds to the nearest sample frame with half frames rounded up. Without an onset it creates 221 frames. Moving that fixed table to frame 221 ends at 442. Extra source properties never change its clock.

`sound! $source begin=.5s;` submits one PCM source. Its positive integer sampleRate and frames determine duration. Set channels to 1 or 2. read(start,count) returns count × channels finite interleaved Float32 samples in arbitrary read order.

```vela
vela! 0.9;
import {float32} from "std:audio";
function read(start,count) {
  const out=[];
  for(let i=0;i<count;i++) out.push(start+i===0?.25:0);
  return float32(out);
}
const source={sampleRate:48000,channels:1,frames:4800,read};
svg! { sound! $source begin=.5s; }
```

### 10.1 Start time and duration

- `duration` is finite and positive. `begin` is an absolute, finite nonnegative start time and defaults to zero. Use seconds, `s` or `ms`, including in inserted expressions.
- `timeline()` computes a local time value. It never schedules audio or changes the default start. To repeat an event, declare it in a bounded loop with an explicit `begin`.
- Each execution of `sound!` creates one event, committed with the same batch of nodes. A 2D child block in `plane` or `mesh` with `uv` may emit sound. A 3D geometry block cannot emit sound directly. Repeated visual sample times, projection, clipping, texture triangles and SVG `use` never retrigger a sound.

### 10.2 Waveform sampling

The read-only global `sampleRate` gives the output sample rate in Hz (48000 by default, or 44100). Let `Fs=sampleRate` and `Q(x)=floor(x×Fs+0.5)` with time in seconds. An event occupies the global frame interval `[K,K+N)` with length `N` of at least 1.

Quantize each absolute boundary once. `K=Q(begin)` and `N=Q(begin+duration)−K`. Events sharing an endpoint meet on the same sample frame.

A PCM reader must give the same samples for repeated or overlapping windows. See [PCM sources](std-audio.md#pcm-sources) for examples.

### 10.3 Mixing

All tracks share a timeline. By default, all events enter the mix. Track selection changes only which events are mixed, preserving evaluation, sampling and original order for every event. All tracks extend to the latest end frame across all events. Unused tracks are silent. Peak checks apply only to the selected mix.

Audio frame 0 coincides with SVG time 0. Gaps are silent. A scalar feeds both channels equally. Each channel accumulates in binary64 in event submission order. Individual sources may exceed `[-1,1]`. The mix peak is checked before final float32 conversion. Out-of-range values raise `E_AUDIO_CLIP` by default. With `clip=hard`, values clamp to the bounds and affected frames are counted. WAV export quantizes each sample `x` to `floor(x×32768+0.5)` and clamps it to `[-32768,32767]`.

## 11 Modules

Each file can statically import named bindings from the standard library and other `.vela` files. A scene entry emits the document. A [script entry](usage.md#scripts) follows library initialization rules and exports `function main(args)`. Only `run` calls it automatically, passing one array of strings. Library files declare reusable computations, graphics and sounds. The entry and each library declare versions independently and can use different version numbers.

### 11.1 Imports and exports

`lights.vela`

```vela lights.vela
vela! 0.9;
const glow="#ed943f";
export const radius=8;
export function slot(i){return 20+30*i;}
export macro lantern(x,y,r=radius){
  ellipse! $x $y $r $(r*1.2) fill=$glow opacity=$(keyframes(time,[[0,.6],[1,1],[2,.6]]));
}
```

`main.vela`

```vela main.vela
vela! 0.9;
import { lantern as lamp, slot } from lights;
duration! 2s;
svg! "0 0 100 40" {
  for(let i=0;i<3;i++){ lamp(slot(i),20); }
}
```

- `import` statements immediately follow the version declaration and precede other top-level statements. Named file imports need at least one name in braces. Named lists allow a trailing comma. `as` gives a local alias. Without it, the exported name is used. Other statements can still use `as` and `from` as identifiers.
- A standard module name `stdModule` must use single or double quotes without escapes. `import {box as cuboid} from "std:3d";` binds `box` from the [3D modeling library](std-3d.md) as `cuboid`. `import {sine} from "std:audio";` imports the sine oscillator from the [audio library](std-audio.md). `import {read} from "std:image";` imports the [image reader](#113-image-bytes). `import {read as readWav} from "std:audio";` imports the [WAV reader](std-audio.md#recorded-voice). `import {println} from "std:io";` binds the script output function. Other names starting with `std:` are errors. Standard modules allow empty lists and use no file lookup at import.
- A bare identifier after `from` names a module in the same directory. `from lights` means `from "./lights.vela"`. The compiler resolves it relative to the importing file without reading a variable of that name or searching other directories. Both forms share a single initialization when they resolve to the same file.
- For imports across directories, filenames with hyphens or names matching reserved words, use quoted relative paths such as `from "../lib/lights.vela"` or `from "./night-sky.vela"`. A `modulePath` uses single or double quotes with no escapes, begins with `./` or `../`, ends with `.vela` and uses `/` as its directory separator. The host restricts access to the allowed project scope.
- `export` can modify top-level `const`, `function`, `extern function` and `macro` declarations. Multiple bindings and destructuring declarations export all their names. Other declarations stay private to the file. Imported names share a namespace with top-level declarations and cannot collide. Inner scopes may shadow imports.
- Imported bindings are read-only. Their arrays and objects retain the reference semantics of section 4. This syntax excludes default imports, re-exports and dynamic imports.
- `import * as ui from panels;` binds the public values of a VELA module to a read-only namespace. Standard modules also support this form, e.g. `import * as d3 from "std:3d";`. Use `ui.width`, `ui.dot(3)` or `ui.dot 3;`. Import macros by name and call them as statements.

#### Functions, fragments and children

`function Dot(x, **attrs){ fragment { circle! $x 5 1 ...$attrs; } }` returns a fragment. `const f=Dot(3, fill:"red");` constructs a value. `emit! $f;` submits it. `Dot! 3 fill=red;` calls and submits once. A final expression returns its value. A trailing semicolon discards it. Empty functions and `return;` yield `undefined`. Defaults apply to omissions and `undefined`, preserving `null`.

Given `function Panel(children=[]){ fragment { g! { for(const f of children){ emit! $f; } } } }`, write `Panel! { Dot! 3; circle! 7 5 1; }`. Evaluate arguments once in source order, then collect the block in caller scope, then apply defaults in parameter order. Omission preserves defaults. An empty block passes an empty array. Ordinary calls contribute nothing. Data submissions skip only `undefined`. A block binds `children` once. Spreads cannot supply it. Explicit fields must be unique. Spreads override fields in source order. `...rest` collects extra positions and `**attrs` collects extra names.

Use `import {assert,error} from "std:error";` for user errors, for example `error("Bad radius",code:"RADIUS");`. Import `inspect` from `"std:fragment"` for a read-only snapshot. Dynamic fragments require an explicit observation time.

#### Placement identity

Every declarative submission creates an instance under its parent. Repeated `emit! $f;` leaves `&f` unchanged. Use `key=` with primitives and user or standard library submissions, for example `emit! $f key=left;`, `Dot! 3 key=$id;` or `circle! 7 5 1 key=right;`. Keys accept strings, safe integers and identities. Duplicate explicit sibling keys raise `E_DUP_KEY`. Within one parent, a key follows reordering. Replacing the source refreshes the contents. Different parents can reuse the same key. Keys preserve paint order and stay out of SVG attributes. See [two discs trading places in the paint order](../examples/identity/placements.vela).

`children[i]` remains the original value. Read-only `children.placements[i]` records the submitted `sourceIdentity` (`undefined` for scalars) and `instanceIdentity`. The root of `inspect(f)` reports `&f` as `sourceIdentity`. Its drawing nodes expose both fields. Ordinary object fields named `key` and named calls such as `f(key: value)` keep their meaning. Migrate ordinary declarative attributes previously written as `key=` to a spread such as `...$({key:value})` or rename the parameter, then rebuild offline packages from source.

### 11.2 Initialization and calls

Before evaluation the compiler checks syntax and export names across all VELA dependencies. The compiler visits imports depth first in each file's written order, initializes dependencies first and runs the entry last. Circular imports are errors. Each module initializes once per compilation. Bindings imported from the same module through multiple paths share their values. Separate compilations share no module state.

A library allows only imports and declarations of `const`, functions and macros at the top level. Library initializers and the functions they call cannot execute `println(value)`, `seed!`, `Math.random()`, `getCTM()`, `getLocalMatrix()` or `d3.project(view,p)`. Put these operations in functions or macros called during entry execution. Initializers may call `noise` and `mdct` from [`std:audio`](std-audio.md).

Functions and macros capture the lexical environment of their declaration. In the example, `lamp` can access `glow` and `radius` even though the entry does not import them. For mutual occlusion, pass the geometry records to a single scene. Macros emit nodes or sound events only when called. Each call expands independently. Wrap repeated instances in named groups to reuse local IDs (§3.2).

#### Host functions

Declare `extern function add(a,b);` or `export extern function add(a,b);` with a semicolon and no body. Ordinary argument rules apply. For example, `add(b:22,a:20)` passes 20 then 22 to the host. Register the function explicitly through the host SDK. The binding key uses the declaring module and original name, even through an import alias. The short name selects the entry module. An archive stores declarations and source locations. The host supplies fresh bindings when loading it for execution.

Before initialization, all linked declarations, including unused ones, require matching registrations. A missing binding raises `E_BINDING`. A wrong parameter count or unknown writable parameter raises `E_SIGNATURE`. Destructuring contributes each bound name, and rest arguments occupy one slot.

Objects are read-only through host arguments by default. The host may request write access by parameter name. A writable argument sharing an object or overlapping bytes with a read-only one raises `E_READONLY` before the callback. Immutable values stay immutable. Completed writes survive a later exception. Calls back into VELA share the caller’s budget. Instance handles expire on reset or close.

For a moving scene, bind a fixed result once, for example `const speed=add(1,2);` then `circle! $(speed*time) 5 2;`. Replay can reuse a matching recorded result. A changing input such as `add(time,2)` in an observed property raises `E_STAGE_EFFECT`.

### 11.3 Image bytes

[`std:image`](std-image.md) exports only `read(path)`. It returns the original PNG, JPEG or WebP file as immutable `Bytes`. Resolve `./` or `../` paths from the file containing the call, within the project root. Reading requires file access. The compiler checks the format and basic structure without decoding pixels.

`data.byteLength` gives the byte count. Values compare by reference and do not support indexing, iteration, text or number conversion, or direct JSON serialization. SVG accepts `Bytes` only in `href` or `xlink:href` on `image` and `feImage`, and only for the three supported image formats.

### 11.4 Typed arrays

In VELA, typed arrays are immutable and compare by reference. Read `a.length`, `a.byteLength` or `a[i]` (zero-based, `undefined` out of bounds). Use `for...of` to iterate. Direct conversion to text, numbers, JSON or image `Bytes` is unsupported. To serialize the elements, use `JSON.stringify(Array.from(a))`.

## 12 Compile-time verification

An entry file can declare one list of immutable numeric inputs after imports and before the first creative statement. Both the defaults and the combined overrides must satisfy every domain and every `where` condition before evaluation.

```vela
vela! 0.9;
params! (N: ℕ[3,100]=12, R: ℝ[2,10]=5)
const r: ℝ(0,2] = R/(2*N);
svg! { circle! 0 0 $r; }
verify! { 0 < r < R; }
verify! ideal { N ≥ 10 → r ≤ R/20; }
```

Annotations check values on binding, reassignment, argument binding and return. Within `where` and top-level `verify!` blocks, semicolons separate read-only propositions. Here `=` means equality and `^` means exponentiation. Ordinary expressions retain their usual semantics. `verify!` checks the current instance, `verify! ideal` checks the parameter family and `verify! artifact` checks encoded assets. Each proposition yields a proof, counterexample or unknown result. See the [verification specification](verification.md) for domains, quantifiers, supported proofs and media semantics.

Libraries can declare `verify! ideal` in their own scope. In a file with an ideal block, fully annotated functions over bounded scalar inputs also generate result checks.

## Appendix Grammar summary

Square brackets mark optional items, braces mark repetition and double quotes mark terminals. See section 4 for `expr` operators and precedence. A `computationBlock` contains only computation statements. Nested branches and loops inherit this restriction. The patterns below apply to declarations and parameters. Destructuring assignment can also replace binding targets with writable properties or indexed elements. Parameters, destructuring patterns and jumps must meet the contextual rules in sections 5 and 6. In `rawText`, the two runs of `=` have equal length and `rawCharacters` stops at the first matching closing delimiter (section 2.3).

```ebnf
file       = "vela!" version ";"
             ( { import } [ params ] { visual | export | verify | duration } | "raw-svg!" string ";" ) ;
params     = "params!" "(" input { "," input } [ "," ] ")" [ "where" claims ] [ ";" ] ;
input      = identifier [ ":" domain ] "=" signedLiteral ;
domain     = ( "ℕ" | "ℤ" | "ℝ" | "ℝ²" | "ℝ³" | "ℝ⁴" ) [ interval ] ;
interval   = ( "[" | "(" ) signedLiteral "," signedLiteral ( "]" | ")" ) ;
verify     = "verify!" [ "ideal" | "artifact" ] claims ;
claims     = "{" proposition ";" { proposition ";" } "}" ;
version    = digit { digit } "." digit { digit } ;
digit      = "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" ;
import     = "import" "{" ( names "}" "from" ( identifier | modulePath )
                          | [ names ] "}" "from" stdModule ) ";"
           | "import" "*" "as" identifier "from" ( identifier | velaPath | stdModule ) ";" ;
velaPath   = modulePath (* .vela *) ;
names      = named { "," named } [ "," ] ;
named      = identifier [ "as" identifier ] ;
export     = "export" ( "const" initialized { "," initialized } ";" | function | external | macro ) ;
visual     = statement | element | emit | special | macro | sound ;
fragment   = "fragment" block ;
emit       = "emit!" value ";" ;
sound      = "sound!" value { ("begin" | "track") "=" value } ";" ;
duration   = "duration!" value ";" ;
element    = name "!" { value } { attribute | spread } ( ";" | block | rawText ) ;
rawText    = "{" { "=" } "|" rawCharacters "|" { "=" } "}" ;
attribute  = name "=" value ;
spread     = "..." insertion ;
value      = atom | string | "$" insertion ;
insertion  = identifier { "." identifierName | "[" expr "]" } | "(" expr ")" ;
name       = QName | quotedQName ;
special    = ( "text!" | "cdata!" | "comment!" ) value ";"
           | "pi!" target value ";" ;
block      = "{" { visual } "}" ;
macro      = "macro" identifier parameters block [ ";" ] ;
parameters = "(" [ parameter { "," parameter } [ "," ] ] ")" ;
parameter  = pattern [ "=" expr ] | "..." pattern | "**" identifier ;
pattern    = identifier | arrayPattern | objectPattern ;
arrayPattern  = "[" { [ parameter ] "," } [ parameter ] "]" ;
objectPattern = "{" [ member { "," member } [ "," ] ] "}" ;
member     = identifier [ "=" expr ] | fieldName ":" pattern [ "=" expr ] | "..." identifier ;
fieldName  = identifierName | jsString | number | "[" expr "]" ;
object     = "{" [ field { "," field } [ "," ] ] "}" ;
field      = identifier | fieldName ":" expr | "..." expr ;
array      = "[" [ argument { "," argument } [ "," ] ] "]" ;
arguments  = "(" [ argument { "," argument } [ "," ] ] ")" ;
argument   = [ "..." ] expr | identifier ":" expr ;
statement  = binding ";" | expr ";" | seed | function | external | block | condition | loop | selection
           | "return" [ expr ] ";" | "break" ";" | "continue" ";" ;
seed       = "seed!" [ number | "$" insertion ] ";" ;
binding    = "const" initialized { "," initialized } | "let" mutable { "," mutable } ;
initialized = pattern "=" expr ;
mutable    = initialized | identifier ;
computationBlock = "{" { statement } [ expr ] "}" ;
external   = "extern" "function" identifier parameters ";" ;
function   = "function" identifier parameters computationBlock [ ";" ] ;
body       = block | expr ";" | seed | condition | loop | selection
           | "return" [ expr ] ";" | "break" ";" | "continue" ";"
           | element | emit | special | sound ;
condition  = "if" "(" expr ")" body [ "else" body ] ;
loop       = "while" "(" expr ")" body
           | "do" body "while" "(" expr ")" ";"
           | "for" "(" [ binding | expr ] ";" [ expr ] ";" [ expr { "," expr } ] ")" body
           | "for" "(" ( "let" | "const" ) pattern "of" expr ")" body ;
selection  = "switch" "(" expr ")" "{" { label { visual } } "}" ;
label      = "case" expr ":" | "default" ":" ;
```
