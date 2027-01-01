# Use JavaScript functions in Vela

From a repository checkout with Rust, Cargo and Node.js 22 or newer, build the in-process Node-API addon once. No npm dependencies are needed.

```sh
node javascript/build.js --release
node examples/extern/node.js
```

The example prints 42 twice. The release build uses less native stack during recursive callbacks. A debug build may exhaust the host stack before a VELA depth limit is reached. Run the same code from a CommonJS file in the repository root.

```js
const { Engine } = require('./javascript')
const engine = new Engine()
engine.register('add', (a, b) => a + b)
const src = `vela! 0.9;
import {println} from "std:io";
extern function add(a,b);
export function main(){println(add(b:22,a:20));}`
const archive = engine.build(src)
for (const input of [src, archive]) {
  const { stdout } = engine.run(input)
  process.stdout.write(stdout)
}
```

Pass source text or the Buffer from `fs.readFileSync('app.vprog')`. For source imports pass `{root: projectDirectory, filename: 'main.vela'}` as the second argument. Register every declaration before execution, including unused ones. The entry uses short names. To bind a dependency use `engine.register('f', fn, {module:'parts/a.vela'})` with its defining path. The default arity is `fn.length`. Set `{arity: 2}` explicitly for JS defaults or rest parameters. Vela binds defaults first and delivers rest as one array.

For a persistent library, call exported functions and close the instance when finished.

```js
const { Engine } = require('./javascript')
const lib = new Engine().register('data', n => new Float32Array(n).fill(0.5))
const i = lib.open('vela! 0.9;extern function data(n);export function vertices(){return data(12288);}')
try {
  console.log(i.call('vertices').length)
} catch (e) {
  console.error(e.code, e.file, e.at, e.message)
} finally {
  i.close()
}
```

Records and arrays expose fields and indexes through proxies. Writes require explicit grants such as `engine.register('paint', a => { a.color = 'blue' }, {writable:['a']})`. Mixed read/write aliases fail before invocation. A throw preserves completed legal writes. Typed arrays are isolated copies. Return a new array to deliver changed samples. Supported types are Uint8, Uint16, Uint32, Float32 and Float64.

Call Vela closures directly inside a callback. Use `retain(f)` during that callback to keep a closure for later calls on the same open instance, then `release(f)`. Both helpers are exported by `./javascript`. Reset and close invalidate old handles. Use `method(value, name, ...args)` for methods that need a receiver, `inspect(fragment)` for a snapshot and `kind(value)` for runtime types. Return Vela handles or ordinary data. Promises, BigInt and unregistered JS functions are rejected. Errors include the Vela file index and character offset when available.

Use `engine.svg(src)`, `engine.scene(src).frame(seconds)` or `engine.audio(src, {start, duration})` for SVG text, frame bytes or interleaved stereo Float32 samples. Media replay requires matching inputs and replayable results. Embedded SVG scripts remain document content.
