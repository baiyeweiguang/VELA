Output a single self-contained VELA file. Begin with !vela 0.2; and emit one SVG root.

Write SVG elements as tag attributes; or tag attributes { children }. Keep SVG names and case. Use name=value. A bare value is literal, including numbers, units, colors and URLs. Quote whitespace and punctuation with JSON double quotes or triple double quotes for raw text. Quote XML names that conflict with keywords. Use !text value; for text in document order, including whitespace. Use !comment value;, !cdata value; and !pi target value; for special nodes. Keep scripts, CSS, event attributes and paths literal.

Optional positional groups after a tag, without parentheses, are svg(viewBox), circle(cx cy r), rect(x y width height), line(x1 y1 x2 y2), ellipse(cx cy rx ry), path(d), polygon(points), polyline(points), text(x y), animate(attributeName), animateTransform(attributeName type), animateMotion(path), mpath(href). Give the complete group before named attributes or use only named attributes. Omit unspecified attributes.

Only $name or $(expression) in a complete value position inserts a computation. The result must be a string or finite number. Use a template string inside the expression for interpolation. Do not put $name inside a quoted SVG value.

Use a JavaScript subset with const, let, function, arrows, dense arrays, ordinary objects, if/else, for, for/of, while, return, break, continue, arithmetic, ===, !==, &&, || and ternary expressions. Use braced blocks, one binding per declaration and explicit semicolons. Start a returned expression on the same line as return. Functions compute data and may recurse. Closures capture lexical bindings. const fixes a binding, containers stay mutable. Use object or array spread for shallow copies. No imports, classes, prototype operations, host calls or randomness.

Use Math.PI/E, abs, min, max, floor, ceil, round, trunc, sqrt, pow, sin, cos, tan, asin, acos, atan, atan2 as Math members. Use String, Number, Number.isFinite, number.toFixed/toString, array.length/push/pop/slice/map/join and string.length/indexing. Write strings with quotes or backticks in computations.

Spread an attribute object with ...name or ...(expression) in a header. Merge overrides in the object first. Duplicate attributes are errors. Define macro name(parameters) { visual and computation statements } before calling name(arguments); in a visual block. Macros expand in place, may branch, loop or recurse, and return no data.

Use native SVG animation nodes and ordinary arrays with join for sequences. Preserve keyTimes, missing defaults, namespace bindings, IDs and references. Repeated macros do not rename IDs.
