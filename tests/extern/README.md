# Cross-host fixtures

From the repository root run

```sh
cargo build --locked
out=$(mktemp -d)
python3 tests/extern/prepare.py target/debug/vela "$out"
# Invoke each SDK test executable twice with these positional arguments
# <runner> "$PWD/tests/extern/src" vela
# <runner> "$out" vprog
```

Accept a directory and extension without a dot. Read each named entry from that directory, using the module loader for source imports. Never recompile a package or consult the source tree in package mode. Fail with a nonzero exit on any failed assertion. Print the case name and result. Report unsupported operations separately as gaps. Use fresh instances except where persistence is tested. Also test SDK-specific conversions, errors and resource ownership.

Use `python3 tests/extern/run.py target/debug/vela` for CLI checks alone.
Append one `--runner 'command with arguments'` per SDK to run both modes
and compare archive hashes after every invocation. Run `cargo build --locked
-p vela-cli` separately to catch feature mismatches hidden by workspace builds.

### Native hosts

Install the [Python wheel](../../docs/extern/python.md) and activate its environment.
On macOS use the commands below. On Linux set `lib=target/release/libvela_c.so`.
The runner stages a private copy of the C library, header and C11 sources,
compiles both the example and the test host and runs them with an empty search
path. Node uses the release addon on its default stack.

```sh
cargo build --release --locked -p vela-cli -p vela-c
node javascript/build.js --release
node --expose-gc tests/extern/node.test.js
lib=target/release/libvela_c.dylib
VELA_TEST_DEPTH=12 python3 tests/extern/run.py target/release/vela \
  --c-sdk "$lib" --runner 'node --expose-gc tests/extern/node.js' \
  --runner 'python3 -I tests/python_extern.py'
```

Repeat with `VELA_TEST_DEPTH=6` for the smaller recursion budget.
In callbacks, return the registered `invoke` reference and a VELA closure
to the host. Applying the first to the second and passing the first back to
`forward` must both yield 42. This passes registered functions by VELA
reference. Register a native callable before using it in a program.

| Entry | Host actions and required checks |
| --- | --- |
| plain | No host bindings. Script stdout 42, 42, 7 on separate lines. |
| extern | Bind add and sub. Same stdout. Omit add and try wrong arity separately. Expect E_BINDING and E_SIGNATURE at line 3 with zero calls. Reject duplicate registration. |
| modules | a.vela f adds one, b.vela f subtracts one. Script stdout 4 then 2. |
| values | echo returns its input, copy constructs a fresh record with the same color. Check negative zero in host. check() returns true. Use pass(x) and object() for retention, stale and foreign handles. |
| write | Authorize only change.a and paint.a. direct(), nested() and buffers(overlapping views) fail before change runs. read tries writing a.nested.color via readonly(), expect E_READONLY. paint assigns blue then fails with a host reason. After write() fails, color() returns blue, a separate instance stays red. |
| callbacks | save retains the closure from make(). Call it twice for 11 then 12. invoke calls its argument. roundtrip() gives 42. recurse() must exhaust the shared budget safely. Test release and reset. |
| batch | data(n) returns n Float32 values of 0.5. probe verifies kind and contents and returns length. batch(12288) and batch(96000) give 12289 and 96001. pass(x) for extra view cases. |
| pcm | source(f) builds {sampleRate:48000,channels:2,frames:3,read:f}. read slices interleaved Float32 [1,-1,.5,-.5,0,0] by frame. Render frames 1 and 2, verify [.5,-.5,0,0], one call. Bad length gives E_AUDIO_SAMPLE. |
| fragment | make calls factory(4) and oscillator(440), checks Fragment and Wave and returns the Fragment. Inspect assertions must run and SVG must contain two circles. |
| media | once returns its argument. Compile and load count zero. Bind a scene, sample seconds 2/0/1/2. First and last frames match, second differs. Exactly two calls including inspect. Fresh SVG export also calls twice. |
| changing (source only, build rejects it) | Same binding, expect E_STAGE_EFFECT before any call for changing input. |

### views

Use real host buffers in one call, including the offset and length. Start with
32 zero bytes and a Float32 view A over bytes [0,16). Ranges below are bytes,
end exclusive. Register touch with only a writable. Return 42 and count calls
without mutating immutable typed arrays. Register observe with both arguments
read-only and return a VELA array containing the original two arguments.
Check that the host sees the expected kind, offset, length and alias relation.
Run conflict(A,B) and the indicated read-only export independently for every row.
Every read-only result must be true with one observe call. All contents stay zero.

| B | conflict result | touch calls | read-only export |
| --- | --- | --- | --- |
| A itself | E_READONLY | 0 | readonly |
| separate Float32 view [0,16) | E_READONLY | 0 | distinct |
| Float32 [12,20) | E_READONLY | 0 | distinct |
| Uint16 [14,18) | E_READONLY | 0 | distinct |
| Float32 [16,32) | 42 | 1 | distinct |
| Float32 [8,8) | 42 | 1 | distinct |
| Float32 [0,16) on independent storage | 42 | 1 | distinct |

## Control measurements

Build the R2 and candidate release executables in separate directories, then run

```sh
python3 tests/extern/bench.py "$R2" target/release/vela > samples.jsonl
python3 tests/extern/bench.py --summary samples.jsonl
```

This requires a POSIX C11 compiler, Node and Python. Each CLI invocation starts
a process with an isolated HOME and PATH. Alternate executable order, checking
the same script and R2-built package. Direct calls use in-process loops including
dispatch, allocation, filling and endpoint reads where applicable. The XYZ and
PCM controls allocate 12,288 and 96,000 Float32 elements respectively. The C
closure passes a context pointer. These controls omit SDK conversion and audio
rendering. Report nearest-rank p50 and p95 per operation for 20 samples after
three warmups. Keep raw JSONL, stderr hashes and tool versions with the report.

For actual SDK timings use the release artifacts above.

```sh
python3 tests/extern/bench.py target/release/vela --c-sdk "$lib" \
  --sdk c --sdk javascript --sdk python > sdk.jsonl
python3 tests/extern/bench.py --summary sdk.jsonl
```

Each host also creates 100 instances and invokes and releases 1,000 retained
closures per instance. Time samples include checking the result. Each sample
uses 1,000 scalar or closure calls or 100 batches. The C probe compares the
entire returned data against its preallocated input. JavaScript and Python
allocate each array and check its endpoints. PCM measures sample transfer.
