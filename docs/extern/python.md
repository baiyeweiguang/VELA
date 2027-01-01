# Python extern functions

Use Python 3.10 or newer, Rust and Maturin 1.9 or newer (1.x). From a checkout, build a release wheel and run [the example](python_demo.py) outside the project.

```sh
work=$(mktemp -d)
maturin build --release --locked -i "$(command -v python3)" -o "$work"
python3 -m venv "$work/env"
"$work/env/bin/python" -m pip install --no-index "$work"/*.whl
cp docs/extern/python_demo.py "$work/"
(cd "$work" && env -u PYTHONPATH env/bin/python python_demo.py)
```

The demo prints 42 twice, reports E_BINDING on line 3 for a deliberately missing registration, then prints 42 from an exported function.

```python
from vela import Engine

source = """vela! 0.9;
import {println} from "std:io";
extern function add(a, b);
export function main(){ println(add(b:22, a:20)); }
"""
engine = Engine().register("add", lambda a, b: a + b)
status, stdout = engine.run(source)
assert engine.run(engine.build(source)) == (status, stdout)
```

- Pass source as `str` or a trusted standalone program as `bytes`. Building stores no Python code. Every execution takes its own snapshot of the registry. For local imports pass `modules=FileModules(entry_path)` with source and register each definition by project-relative path, for example `engine.register("f", fn, module="a.vela")`. Packages need no loader.
- Callables receive positional bindings in declaration order. Use `arity=n` for variadic or uninspectable functions. Pass a VELA function to Python to invoke it synchronously. For a Python function used as a value, declare and register it, then pass its VELA reference. Async functions are unsupported.
- Catch `vela.VelaError`. Read `error.code`, `error.diagnostic()` and `error.__cause__` for the original Python failure. Missing and mismatched bindings fail before initialization.
- Use `with engine.instance(source) as vm:` and `vm.call("name", *args, time=0)` for persistent exports. The instance and its values stay on their creating thread. Call retained closures directly, including during a callback. Reentry shares the active budget. Configure `Engine(limits=vela.Limits(depth=32))` or set `vm.set_cancel(check)` for cooperative cancellation. The VM cannot interrupt blocked Python code. Closing releases the registry snapshot. Reset invalidates old values and clears cancellation. Call `value.release()` to drop a root early.
- `None` means null. Use `vela.undefined` for undefined. Inputs accept bool, finite float, integers up to ±(2**53 − 1), Unicode strings, lists, tuples and string-keyed dictionaries. Container transfers preserve shared references and cycles within a call. Use `vm.utf16(units)` for unpaired UTF-16 code units.
- VELA objects arrive as `vela.Value`. Use `v.kind`, `v[key]`, `v.same(other)`, `v.identity()`, `v.method(name, *args)` or `fragment.inspect()`. Arguments are read-only by default. Register `mutable=["target"]` to allow writes such as `target["color"] = "blue"` through that declared parameter. Mixed read/write aliases fail before Python runs. Writes before an exception remain visible.
- Pass `bytes`, `bytearray`, `array.array` or a one-dimensional contiguous memoryview over them in native B, H, I, f or d format. The SDK snapshots the exporter once per input graph. `v.view_info` gives format, byte offset and element count. `v.same_storage(other)` tests storage sharing. `v.buffer(start, count)` takes element indices and returns a read-only copy valid after close. Typed arrays remain immutable.
- `engine.svg(program)` exports SVG including document scripts. `with engine.scene(program) as scene:` lets you sample pixel bytes with `scene.frame(seconds)`. `engine.audio_events(program, start, duration)` returns each event's PCM samples for a window in seconds.
