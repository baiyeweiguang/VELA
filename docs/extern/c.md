# C host

Use Rust/Cargo and a C11 compiler on macOS or Linux. From the repository
root, build the shared library and CLI, then try the example in a fresh
directory. A prebuilt SDK needs only `vela.h` and the matching shared library
for linking. The CLI below is used once to make the standalone package.

```sh
cargo build --locked --release -p vela-c -p vela-cli
work=$(mktemp -d)
cp crates/vela-c/include/vela.h crates/vela-c/examples/add.c "$work/"
cp target/release/libvela_c.* target/release/vela tests/extern/src/extern.vela "$work/"
cd "$work"
cc -std=c11 add.c -L. -lvela_c -Wl,-rpath,"$PWD" -o add
./add extern.vela
./vela build extern.vela -o extern.vprog
rm extern.vela
./add extern.vprog
```

Both runs print 42, 42 and 7 on separate lines. The complete
[example](../../crates/vela-c/examples/add.c) checks each result, writes
`vela_output(e)` using its byte length and calls `vela_close(e)` even on error.
Register before execution. For `extern function add(a,b);` use
`vela_register_f64_2(e,"add",add)` with
`double add(double a,double b) { return a+b; }`.

For dynamic arguments or results use a callback like this one. Register
`extern function data(n);` with `vela_register(e,"","data",1,NULL,0,data,NULL)`.

```c
static vela_value data(vela_context c, const vela_value *args, size_t n, void *user) {
    (void)user;
    double count;
    float values[12288];
    if (n != 1 || !vela_as_number(c, args[0], &count) || count != 12288)
        return vela_fail(c, "expected 12288 samples");
    for (size_t i = 0; i < 12288; ++i) values[i] = 0.5f;
    return vela_typed(c, 'f', values, sizeof values);
}
```

* A zero status or token signals failure. Print `vela_error()` before another
  failure on this thread. A failed context operation fails the callback.
  Return `vela_null(c)` for null. Strings use UTF-8 byte lengths including
  embedded NULs. Use `vela_utf16` and `vela_units` for unpaired surrogates.
* Use the defining project-relative module path instead of `""` for imports.
  Arguments arrive in declaration order. Replace `NULL,0` with a list of
  writable parameter names and its length to grant writes. Overlapping
  read-only and writable arguments fail before entry. Writes survive errors.
  `vela_typed` copies once. Use `vela_bytes` once and `vela_view` for shared
  immutable windows. `vela_buffer` copies the requested elements out.
* For libraries, load, call `vela_start`, then `vela_call` repeatedly.
  `vela_scope` builds arguments or examines results. Use `vela_invoke` inside
  callbacks and `vela_apply` for a retained closure between calls. Callback
  values and spans expire on return. Release every token from `vela_retain`,
  `vela_scope`, `vela_call` or `vela_apply` with `vela_release(e,v)`. Reset,
  replacement execution and close retire the instance and its tokens.
* Keep the engine on its creating thread. Keep callback code and userdata
  alive through close. Never unwind or longjmp through the SDK. Native code
  and packages must be trusted. A VM budget cannot interrupt a blocking C
  function. See the [header](../../crates/vela-c/include/vela.h) for lifetimes
  and the [C tests](../../crates/vela-c/tests/host.c) for complete calls.
