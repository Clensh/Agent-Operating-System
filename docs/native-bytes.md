# Run byte calculations inside tests

Use this when a test spends time scanning **initialized, private byte buffers**. The language still owns the test, fixtures, mocks and assertions. Only the integer calculation moves into [the Rust implementation](../src/command/bytes/reduce.rs). A small input or an already vectorized loop can be faster as written.

| Situation | Entry point |
| --- | --- |
| JavaScript or TypeScript running directly in Node | Enable `native_bytes` for that step |
| Python | Import individual functions from `aos_bytes` in the test module |
| Programs that can call a C function | Link `aos_bytes.o` or open `libaos_bytes.so.1` |
| Other runners and systems without a foreign function interface | Keep one `aos ci reduce` process open for a batch |

**Never use a sum, count or XOR to prove two documents are equal.** Reordering bytes preserves all seven results. Use [exact output checking](test-execution.md#check-binary-output-directly), [JSON assertions](json-assertions.md) or [record comparison](record-assertions.md) for equality.

## Opt in for one step

```json
{
  "version": 1,
  "steps": [
    {
      "id": "packet-tests",
      "native_bytes": true,
      "argv": ["node", "--test", "packets.test.mts"]
    }
  ]
}
```

The flag defaults to false. It also works with a named runner or a suite. Agent OS sets `AOS_BYTES_SDK` for the test commands to the resolved directory in the same Linux release as `aos`. Discovery and fixture generation run without that setting. A build step using `prepare` cannot opt in.

Only `runner: "node"` and direct `node` or `nodejs` commands get the Node preload automatically. Wrappers, npm, shells, absolute executables and the TypeScript compiler keep their own arguments. A standalone `aos` binary without the SDK still runs the original commands. Code that imports the optional SDK should handle its absence.

The step result includes `native_bytes.sdk` and `native_bytes.node_preloads`. The latter counts commands configured with the preload. Check the in-process counters to see how much work qualified.

## JavaScript and TypeScript

For a standalone Node test outside a manifest, run the following in a trusted checkout.

```sh
node --require "$(aos ci sdk --node-preload)" --test packets.test.mts
```

The [preload](../os/runtime/ci/preload.cjs) wraps `reduce` and `reduceRight` on the shared typed array prototype for that Node isolate. The wrapper is observable through reflection, function identity and stack traces. Leave it off for instrumented tests, coverage, debuggers, profiles, other loaders, code testing those methods themselves or code that depends on getting a callback at every iteration. Known conflicting options, including nonempty `NODE_OPTIONS` and `NODE_V8_COVERAGE`, disable automatic loading. There is no global change to `NODE_OPTIONS` or the host runtime.

A matching call uses an ordinary fixed-length `Uint8Array` or Node `Buffer` of 64 to 4,294,967,295 bytes. It takes a two-parameter arrow with a [recognized expression](../os/runtime/ci/byte-callback.cjs), simple parameter names and the seed below. Node can [strip TypeScript annotations](https://nodejs.org/api/typescript.html) before the adapter sees the function. Whitespace and parameter names may vary. Unrecognized functions, side effects, proxies, other seeds, shared memory and resizable buffers go to the original method. No callback is run speculatively.

| Calculation | Example arrow | Seed or empty result | ABI code |
| --- | --- | ---: | ---: |
| Sum | `(a, b) => a + b` | 0 | 0 |
| XOR | `(a, b) => a ^ b` | 0 | 1 |
| OR | `(a, b) => a \| b` | 0 | 2 |
| AND | `(a, b) => a & b` | 255 | 3 |
| Count a byte | `(a, b) => a + (b === 10 ? 1 : 0)` | 0 | 4 |
| Minimum | `(a, b) => a < b ? a : b` | 255 | 5 |
| Maximum | `(a, b) => a > b ? a : b` | 0 | 6 |

The count requires a seed and an unsigned decimal literal from 0 to 255. `a + (b === 10)` also works. The other operations allow an omitted seed for nonempty arrays. An empty array keeps the normal [typed array behavior](https://tc39.es/ecma262/multipage/indexed-collections.html#sec-%typedarray%.prototype.reduce), including exceptions.

Linux x86-64 uses a [Node-API](https://nodejs.org/api/n-api.html#napi_get_typedarray_info) add-on to read the exact view synchronously. Finish all writes, including pending asynchronous reads into the buffer, before making the call. If add-ons are unavailable, the adapter can use a WebAssembly module with no imports, a 64 KiB staging area and 128 KiB of linear memory per isolate. If neither backend loads, the methods stay unchanged. Neither backend retains the buffer.

In a CommonJS test, compare the counters before and after the operation. Read them in the process running the test. Node's test runner may use a separate process for each file.

```js
const {stats} = require(process.env.AOS_BYTES_SDK + '/preload.cjs')
const before = stats()
const total = packet.reduce((a, b) => a + b, 0)
const after = stats()
console.log(after.backend, after.calls - before.calls, after.bytes - before.bytes)
```

`bytes` counts submitted bytes. Minimum, maximum, AND and OR may finish reading as soon as the answer cannot change. The input must remain valid for the entire call. Use public test data. These operations have data-dependent timing.

## Python

Use local imports. This example keeps the built-in function available on machines without the release.

```python
import os
import sys
from builtins import sum as byte_sum

if sdk := os.environ.get("AOS_BYTES_SDK"):
    sys.path.insert(0, sdk)
    try:
        from aos_bytes import sum as byte_sum
    finally:
        sys.path.pop(0)

assert byte_sum(b"\0\xff" * 4096) == 1_044_480
```

[The Python module](../os/runtime/ci/aos_bytes.py) supplies `sum`, `min`, `max`, `count(data, byte)`, `reduce` and `available()`. It borrows only exact immutable `bytes` of at least 1,024 bytes. Use `reduce` with `operator.add`, `operator.xor`, `operator.or_` or `operator.and_` and no initializer. A custom callable, a byte subclass, a nonzero sum start, a key function and other unsupported inputs take the ordinary Python path. The module leaves `builtins` and `functools` alone.

## Native programs

See [complete examples for C++, Rust, Go, Swift, C#, Ruby, PHP and Java](byte-clients.md). Each one checks the same buffer and fails if the answer changes.

Read `aos ci sdk` once to locate the include directory, object and library in one release. See [the C header](../os/runtime/ci/aos_bytes.h) for the ownership and length limits. For example, count LF bytes, including any that follow embedded NULs.

```c
#include <aos_bytes.h>

uint64_t feeds(const void *data, size_t length) {
    return aos_reduce_bytes_v1(data, length, AOS_COUNT, 10);
}
```

The fourth argument is zero for operations other than count. A return value of `UINT64_MAX` signals an invalid request. An explicit length of zero permits a null pointer and returns the identity in the table. The pointer for a nonempty buffer must be valid, contiguous and unchanged for the duration of the call. Pass no more than `UINT32_MAX` bytes.

## Any language over a pipe

Start `aos ci reduce OP COUNT MAX_MIB` once. Choose `sum`, `xor`, `or`, `and`, `count=BYTE`, `min` or `max`. Send 1 to 1,048,576 frames, each limited to the requested 1 to 16 MiB. Prefix each frame with its unsigned four-byte length in big-endian order. There is no reference frame. A zero-length frame is valid.

The process replies immediately with the one-based frame number, one space, the exact decimal result and a newline. Read each reply before the next write to avoid filling both pipes. Close stdin and require a successful exit. Truncation, oversized frames and trailing data fail the session even if earlier replies succeeded. The reader consumes the complete frame using a 64 KiB buffer.

```sh
printf '\000\000\000\003A\000B\000\000\000\000' | aos ci reduce sum 2 1
# 1 131
# 2 0
```

## Check the benefit

See the [timings for JavaScript, TypeScript and ten other languages](benchmarks/0.9.7.md), including 17 programs checked over a pipe.

Use the same runtime, test files, seeds, working set and CPU quota. Alternate the original and accelerated versions. Include a deliberately wrong expected result and an observable callback. Compare the time inside the operation, CPU time and whole-job time separately. Check the number of named tests and the failure identity in each run. Keep the ordinary path when it wins.
