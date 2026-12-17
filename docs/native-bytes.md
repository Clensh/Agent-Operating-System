# Run byte calculations inside tests

Use this when a test spends time scanning **initialized, private byte buffers**. The language still owns the test, fixtures, mocks and assertions. The integer calculation or byte search runs in [the Rust implementation](../src/command/bytes/reduce.rs). A small input or an already vectorized loop can be faster as written.

| Situation | Entry point |
| --- | --- |
| JavaScript or TypeScript running directly in Node | Pass `--native-bytes` to `aos ci exec` or enable `native_bytes` for that step |
| Python | Import individual functions from `aos_bytes` in the test module |
| Several answers for each input | [Compile a list once](#several-checks-on-one-buffer) or send it to the stream command |
| Programs that can call a C function | Link `aos_bytes.o` or open `libaos_bytes.so.1` |
| Other runners and systems without a foreign function interface | Keep one `aos ci reduce` process open for a batch |

**Never use a sum, count or XOR to prove two documents are equal.** Reordering bytes preserves all seven reductions. A matching position also says nothing about the remaining bytes. Use [exact output checking](test-execution.md#check-binary-output-directly), [JSON assertions](json-assertions.md) or [record comparison](record-assertions.md) for equality.

## Opt in for one command

Use the [foreground launcher](ci-exec.md#accelerate-byte-calculations-in-a-test) from a trusted checkout. All Agent OS flags go before the first `--`.

```sh
aos ci exec --plan --native-bytes -- node --test packets.test.mts
aos ci exec --native-bytes -- node --test packets.test.mts
aos ci exec --native-bytes -- python3 -m pytest -q
```

Python tests opt in to particular calculations with [an explicit import](#python). A command that uses none of the SDK functions gets no benefit from adding the flag. Keep the existing command for coverage and profiling. With a matching SDK, the launcher supplies `AOS_BYTES_SDK` even when automatic Node loading is disabled.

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

## Measure your runner

With a Linux runner bundle and Node 24, run `python3 scripts/benchmark-adapters /path/to/bin/aos --rounds 6 > adapters.jsonl`. Add `--foreground` to run the same cases through `ci exec` with one thread. In that mode the driver checks Node’s JUnit output itself, including names and timing fields. Use a private results path. The driver creates fresh JavaScript and TypeScript processes and rotates all orders of the standard, WebAssembly and Node-API paths. It uses the same [test cases](../scripts/qa/adapter_latency.mts), checks the expected answers, verifies actual backend use and requires matching JUnit inventories. It includes a callback with side effects that must run for every byte.

Compare `wall_us` and `cpu_us` for full commands. Compare each `cases[].ns` with the same name and repetition count. The first cycle has `seq=-1`. Record it separately. The cases include full scans and immediate decisions. A speedup for sums does not predict the performance of a search that usually stops after its first byte.

See [command, CPU and individual case times on two architectures](benchmarks/0.9.24.md#byte-operations-in-node) for an example that includes the slower cases.

## JavaScript and TypeScript

For a direct Node invocation without the Agent OS launcher, request the adapter explicitly in a trusted checkout.

```sh
node --require "$(aos ci sdk --node-preload)" --test packets.test.mts
```

The [preload](../os/runtime/ci/preload.cjs) wraps `reduce`, `reduceRight` and the [six search methods](#find-the-first-or-last-matching-byte) on `Uint8Array.prototype` in that Node isolate. Other typed arrays retain their inherited methods. The wrapper is observable through reflection, function identity and stack traces. Leave it off for instrumented tests, coverage, debuggers, profiles, other loaders, code testing those methods themselves or code that depends on getting a callback at every iteration. Known conflicting options, including nonempty `NODE_OPTIONS` and `NODE_V8_COVERAGE`, disable automatic loading. There is no global change to `NODE_OPTIONS` or the host runtime.

A matching reduction uses an ordinary fixed-length `Uint8Array` or Node `Buffer` of 64 to 4,294,967,295 bytes. It takes a two-parameter arrow with a [recognized expression](../os/runtime/ci/byte-callback.cjs), simple parameter names and the seed below. Node can [strip TypeScript annotations](https://nodejs.org/api/typescript.html) before the adapter sees the function. Whitespace and parameter names may vary. Unrecognized functions, side effects, proxies, other seeds, shared memory and resizable buffers go to the original method. No callback is run speculatively.

| Calculation | Example arrow | Seed or empty result | ABI code |
| --- | --- | ---: | ---: |
| Sum | `(a, b) => a + b` | 0 | 0 |
| XOR | `(a, b) => a ^ b` | 0 | 1 |
| OR | `(a, b) => a \| b` | 0 | 2 |
| AND | `(a, b) => a & b` | 255 | 3 |
| Count a byte | `(a, b) => a + (b === 10 ? 1 : 0)` | 0 | 4 |
| Minimum | `(a, b) => a < b ? a : b` | 255 | 5 |
| Maximum | `(a, b) => a > b ? a : b` | 0 | 6 |

For counts, start at zero. You can add a Boolean as in `a + (b === 10)` or choose between zero and one with `a + (b === 10 ? 0 : 1)`. A conditional can also choose between the unchanged count and the count plus one, in either order. The condition may only inspect the byte. The other operations allow an omitted seed for nonempty arrays. An empty array keeps the normal [typed array behavior](https://tc39.es/ecma262/multipage/indexed-collections.html#sec-%typedarray%.prototype.reduce), including exceptions.

### Find the first or last matching byte

For inputs from 1,024 to 4,294,967,295 bytes, the same opt-in covers `every`, `some`, `find`, `findLast`, `findIndex` and `findLastIndex`. Use a single-parameter arrow that compares the byte with decimal, hexadecimal or binary integer literals from 0 to 255. Use `===`, `!==`, `<`, `<=`, `>` or `>=` with the byte parameter on either side. Combine comparisons with parentheses, `&&` and `||`. To negate a condition, put parentheses around the whole condition as in `!(b >= 48 && b <= 57)`. The adapter computes which of the 256 byte values satisfy the expression. It recognizes a contiguous interval or its complement and uses a 32-byte membership table for other sets. It never evaluates source text.

```ts
const printable = packet.every((b: number) => 32 <= b && b <= 126)
const nonPrintable = packet.reduce((n, b) => !(32 <= b && b <= 126) ? n + 1 : n, 0)
const invalid = packet.findIndex(b => b < 32 || b > 126)
const digit = packet.findLast(b => b > 47 && b < 58)
const other = packet.some(b => b <= 47 || b >= 58)
const lastLF = packet.findLastIndex(b => b === 10)
const fields = packet.reduce((n, b) => n + (b === 9 || b === 10 || b === 13 ? 1 : 0), 0)
const identifierBytes = packet.every(b =>
    (b >= 65 && b <= 90) || (b >= 97 && b <= 122) || b === 95)
```

Bit fields use the same path. Put the bitwise operation in parentheses, keep the byte on the left and use one literal operand with `&`, `|` or `^`. Parentheses matter because equality binds before bitwise operations. Both operands in a comparison must describe bytes.

```ts
const continuations = packet.reduce((n, b) => n + ((b & 0xC0) === 0x80 ? 1 : 0), 0)
const reserved = packet.findIndex(b => (b & 0b10000001) !== 0)
const letters = packet.every(b => (b | 32) >= 0x61 && (b | 32) <= 0x7A)
```

The adapter computes a truth table for the literal expression. It leaves `b => b & 2 === 2`, `b => (b & externalMask) === 2`, extra statements and function calls to JavaScript. No callback is evaluated to discover a pattern.

[JavaScript results](https://tc39.es/ecma262/multipage/indexed-collections.html#sec-%typedarray%.prototype.findindex) stay the same. Index methods return a zero-based index or −1. Value methods return the byte or `undefined`. `every` can stop on the first counterexample. Captured variables, extra parameters, calls, blocks, noncanonical numbers and source longer than 384 UTF-16 code units use the original callback. The adapter keeps up to 16 recognized spellings across repeated closures. No test result or buffer is reused. The adapter can remember that a spelling needs delegation. It always passes the current closure to the original method.

On views of 128 to 1,023 bytes each search method can reuse its last two distinct predicates that reached the backend on a longer input. A match in the first 24 bytes checked in JavaScript does not qualify. A new closure must have the same source as one of these verified expressions. Otherwise the method runs the original callback. The adapter keeps no input, callback or search result in these two slots.

Use the ordinary method for workloads dominated by short inputs or immediate matches. Include existing library alternatives such as [Buffer.includes](https://nodejs.org/api/buffer.html#bufincludesvalue-byteoffset-encoding) in your measurements.

### Execution and counters

Linux x86-64 and ARM64 runners use a [Node-API](https://nodejs.org/api/n-api.html#napi_get_typedarray_info) add-on to read the exact view synchronously. Finish all writes, including pending asynchronous reads into the buffer, before making the call. If add-ons are unavailable, the adapter can use a WebAssembly module with no imports, a 64 KiB staging area and 128 KiB of linear memory per isolate. If neither backend loads, the methods stay unchanged. Neither backend retains the buffer.

In a CommonJS test, compare the counters before and after the operation. Read them in the process running the test. Node's test runner may use a separate process for each file.

```js
const {stats} = require(process.env.AOS_BYTES_SDK + '/preload.cjs')
const before = stats()
const total = packet.reduce((a, b) => a + b, 0)
const after = stats()
console.log(after.backend, after.calls - before.calls, after.bytes - before.bytes)
```

`calls` counts eligible calculations completed by the adapter. `edges` counts the subset resolved in JavaScript by checking up to 24 bytes at the requested end of a view of at least 1,024 bytes. Subtract `edges` from `calls` for the number sent to the backend. `bytes` counts submitted bytes. Searches, minimum, maximum, AND and OR may finish reading as soon as the answer cannot change. `operations` gives counts by reduction or search method. `fallback` counts calls delegated to the original methods. The input must remain valid for the entire call. Use public test data. These operations have data-dependent timing.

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

[The Python module](../os/runtime/ci/aos_bytes.py) supplies `sum`, `min`, `max`, `count(data, byte)`, `reduce` and `available()`. These individual functions borrow only exact immutable `bytes` of at least 1,024 bytes. Use `reduce` with `operator.add`, `operator.xor`, `operator.or_` or `operator.and_` and no initializer. A custom callable, a byte subclass, a nonzero sum start, a key function and other unsupported inputs take the ordinary Python path. The module leaves `builtins` and `functools` alone.

Use `find_range(data, lo, hi, outside=False, reverse=False)` for the first byte in an inclusive interval. It returns a zero-based index or −1. Use `outside=True` to match the complement or `reverse=True` to search from the end. For example, `find_range(b"012x", 48, 57, outside=True)` returns 3. Single-byte equality uses the Python byte string search on built-in byte buffers.

## Native programs

See [complete examples for C++, Rust, Go, Swift, C#, Ruby, PHP and Java](byte-clients.md). Each one checks the same buffer and fails if the answer changes.

Read `aos ci sdk` once to locate the include directory, object and library in one release. See [the C header](../os/runtime/ci/aos_bytes.h) for the ownership and length limits. For example, count LF bytes, including any that follow embedded NULs.

```c
#include <aos_bytes.h>

uint64_t feeds(const void *data, size_t length) {
    return aos_reduce_bytes_v1(data, length, AOS_COUNT, 10);
}
```

Pass zero as the fourth argument for reductions other than count. A return value of `UINT64_MAX` signals an invalid request. An explicit length of zero permits a null pointer and returns the identity in the table. The pointer for a nonempty buffer must be valid, contiguous and unchanged for the duration of the call. Pass no more than `UINT32_MAX` bytes.

### Range search contract

Check for `byte_search` in `aos ci sdk` before using this extension with a library. The shared function remains `aos_reduce_bytes_v1`. The library and the stream command both return the **one-based** position, or **zero** if absent. Empty input has no match. The bounds are inclusive, from 0 to 255 with the lower bound first.

| Search | C operation | Code | Stream argument |
| --- | --- | ---: | --- |
| First byte inside | `AOS_FIRST_IN` | 16 | `first-in=48..57` |
| First byte outside | `AOS_FIRST_OUT` | 17 | `first-out=48..57` |
| Last byte inside | `AOS_LAST_IN` | 18 | `last-in=48..57` |
| Last byte outside | `AOS_LAST_OUT` | 19 | `last-out=48..57` |

For these four calls, pack the lower bound into the high byte of the argument and the upper bound into the low byte. For example, `aos_reduce_bytes_v1(data, length, AOS_FIRST_OUT, (48u << 8) | 57u)` finds the first non-digit. In a stream, `first-in=10` is short for `first-in=10..10`.

## Several checks on one buffer

Use a batch when several checks need the same data. The interface preserves order and repeated operations, including empty input. Each call computes fresh results. A position starts at **1** and a missing match returns **0** in all batch APIs. This differs from Python `find_range` and JavaScript `findIndex`.

Use 1 to 32 comma-separated names without spaces. Use one to three decimal digits per byte. For example, `sum,count=0,first-out=32..126` asks for the sum, the number of zero bytes and the first byte outside printable ASCII.

### Match a set of bytes

Use `+` to combine individual values and inclusive ranges. Each matching position counts once even if two terms include its value. This grammar works in `aos ci reduce`, in [suite output checks](test-execution.md#check-properties-of-a-binary-stream) and in both batch adapters. Check for `byte_set` in `aos ci sdk` when supporting older releases. A list can contain up to 1,024 ASCII bytes.

| Operation | Meaning |
| --- | --- |
| `count-in=9..13+32` | Count ASCII whitespace. |
| `count-out=48..57+65..70+97..102` | Count every byte outside the hexadecimal alphabet. |
| `first-in=0+10+13` | Locate the first NUL, LF or CR. |
| `last-out=9+32..126` | Locate the last byte outside tab and printable ASCII. |

All four searches accept sets. As before, their results are one-based positions or zero for no match. The complement includes all 256 possible byte values outside the set.

### Ranges and fixed bits

On inputs of at least 16 KiB, native counts can replace a table lookup with a simpler test. This also applies to languages that call the SDK through a binding. The [fixed-bit check](../src/command/bytes/class/field.rs) reconstructs the whole table for `(byte & bits) == value` or its complement. The [interval check](../src/command/bytes/class/band.rs) counts changes between neighboring bits, including the boundary between 255 and 0.

* Two changes describe one interval or its complement.
* Four changes can describe two equal intervals that differ by a single bit. The check proves that clearing that bit maps the entire second interval onto the first. For example, `65..90+97..122` covers both cases of ASCII letters.
* Other shapes keep the table lookup. There is no sampling or approximate match.

Grouped counts require every set in the group to qualify. AVX2 can handle up to four intervals together. NEON uses at most two together, or four when all sets are fixed-bit tests. The WebAssembly fallback specializes single counts.

AVX2 and NEON searches check the requested end first. On views of at least 16 KiB, AVX2 scans the first 4 KiB in the requested direction before checking the shape. NEON scans 1 KiB first. When a rule qualifies, a single test can rule out four vectors at once. The first matching block is searched in the requested order. Reverse searches still return positions from the beginning of the view. Other targets keep their usual search routines.

For native code, pass 32 initialized bytes to `aos_classify_bytes_v1`. The flag for `b` is bit `b & 7` in byte `b >> 3`. For example, count tabs, spaces and newlines with the same mask on either endianness.

```c
#include "aos_bytes.h"

uint64_t separators(const unsigned char *data, size_t n) {
    uint8_t mask[AOS_BYTE_MASK_SIZE] = {0};
    const uint8_t values[] = {9, 10, 32};
    for (size_t i = 0; i < sizeof values; ++i) {
        unsigned b = values[i];
        mask[b >> 3] |= 1u << (b & 7);
    }
    return aos_classify_bytes_v1(data, n, AOS_COUNT, mask);
}
```

Pass `AOS_FIRST_IN`, `AOS_FIRST_OUT`, `AOS_LAST_IN` or `AOS_LAST_OUT` to search. Invert all mask bits before the call to count nonmembers. An invalid request returns `UINT64_MAX`. Keep the whole mask and input stable until the call returns.

### Batch native set checks

Look for `byte_set.batch_symbol` in `aos ci sdk`. Pass `aos_classify_many_v1` between 1 and 32 records. Each record is one opcode byte followed by the same 32 mask bytes as a single call. Pack the records without padding. Supply a separate, naturally aligned `uint64_t` result for each record. The function returns the number of records on success. Invalid requests return zero and leave the output unchanged.

For example, count tabs and line feeds, then find the last of either. Empty input yields two zeros.

```c
#include "aos_bytes.h"

int count_and_last(const void *data, size_t n, uint64_t out[2]) {
    uint8_t ops[2 * AOS_BYTE_SET_RECORD_SIZE] = {0};
    ops[0] = AOS_COUNT;
    ops[AOS_BYTE_SET_RECORD_SIZE] = AOS_LAST_IN;
    // Mask byte 1 covers values 8 through 15. Bits 1 and 2 select 9 and 10.
    ops[2] = ops[AOS_BYTE_SET_RECORD_SIZE + 2] = 6;
    return aos_classify_many_v1(data, n, ops, 2, out) == 2;
}
```

The native implementation can use a zero count to rule out related searches over the same bytes. It discards these deductions after each chunk. It never keeps the input or the results for another call.

### Mix numeric, range and set checks

For Node, TypeScript or Python, pass all the operations to one `batch`. A mixed list can now cross the native boundary in a single call. The adapter returns a fresh result in request order each time, including on an empty input. Older libraries can still run the checks separately.

For bindings that call C, inspect `byte_program` in `aos ci sdk`. If present, `aos_check_many_v1` accepts one to 32 consecutive records of 33 bytes each.

| Check | First byte | Next 32 bytes |
| --- | --- | --- |
| Numeric or range | Opcode from the header | Unsigned 32-bit argument, least significant byte first, followed by 28 zero bytes |
| Set | `AOS_BYTE_SET_FLAG` combined with the opcode using bitwise OR | Membership bitmap as above |

Pass a separate, aligned array of `uint64_t` results. The function validates every record before writing. Reject a return value different from the requested count. Each input must remain valid and unchanged for the duration of the call.

This example returns the byte sum, the number of tabs or line feeds and the position of the first non-ASCII byte. On `{9, 10, 65, 255}` it returns `{339, 2, 4}`.

```c
#include "aos_bytes.h"

int inspect_bytes(const void *data, size_t n, uint64_t out[3]) {
    uint8_t ops[3][AOS_BYTE_SET_RECORD_SIZE] = {
        {AOS_SUM},
        {AOS_BYTE_SET_FLAG | AOS_COUNT, 0, 6},
        {AOS_FIRST_OUT, 127}
    };
    return aos_check_many_v1(data, n, &ops[0][0], 3, out) == 3;
}
```

### Compile the list once

In a step with `native_bytes` enabled, a Node or TypeScript test can load the [explicit API](../os/runtime/ci/aos_bytes.cjs). The module itself leaves prototypes alone. `aos ci sdk` reports the declaration file in `byte_typescript` when it is available. For an ES module, obtain `require` with `createRequire(import.meta.url)` from `node:module`. Outside Agent OS, point `AOS_BYTES_SDK` at the directory printed by `aos ci sdk --include`.

```js
const assert = require('node:assert/strict')
const {batch} = require(process.env.AOS_BYTES_SDK + '/aos_bytes.cjs')
const check = batch('sum,count=0,first-out=32..126')
assert.deepEqual([...check(Buffer.from([65, 0, 66]))], [131, 1, 2])
assert.deepEqual([...check(new Uint8Array())], [0, 0, 0])
```

The callable accepts a fixed, private `Uint8Array` or `Buffer`. It returns a fresh `Float64Array`. Even the largest allowed sum is an exact integer in this format. Read `backend` from the same module. With `node-api`, single-byte counts, numeric reductions and simple interval searches share one native call. Set operations use a second batch when supported. With `wasm` each operation runs separately on bounded copies. These explicit calls are independent of the preload counters.

Python tests can import [`batch`](../os/runtime/ci/aos_bytes.py) using the same path as the [individual helpers](#python). The callable accepts exact immutable `bytes` and returns a fresh tuple. The module groups set operations separately from ordinary reductions and returns results in the requested order. When the shared library is unavailable, the set fallback translates at most 32 KiB at a time.

```python
from aos_bytes import batch

check = batch("sum,count=0,first-out=32..126")
assert check(b"A\0B") == (131, 1, 2)
assert check(b"") == (0, 0, 0)
```

### Link a native client

Check for `byte_batch` in `aos ci sdk` on a mixed-version fleet. Pass a flat array of consecutive 32-bit operation and argument pairs, then the **pair count**. The output needs one 64-bit slot per pair. All input must be stable for the whole call. Keep both arrays naturally aligned and keep the output separate from both inputs. As with individual operations, a nonempty data pointer must be readable for the supplied length and the limit is `UINT32_MAX` bytes.

```c
#include <aos_bytes.h>
#include <assert.h>

int main(void) {
    const unsigned char data[] = {65, 0, 66};
    const uint32_t ops[] = {AOS_SUM, 0, AOS_COUNT, 0, AOS_FIRST_OUT, (32u << 8) | 126u};
    uint64_t answers[3];
    if (aos_reduce_many_v1(data, sizeof data, ops, 3, answers) != 3) return 1;
    assert(answers[0] == 131 && answers[1] == 1 && answers[2] == 2);
    return 0;
}
```

The function validates every operation before writing any answer. Invalid requests return zero with the output unchanged. Only consume results when the return value matches the nonzero count. All the usual pointer and lifetime rules in the [header](../os/runtime/ci/aos_bytes.h) still apply.

### What gets faster

The [x86-64 dispatcher](../src/command/bytes.rs) waits until enough work has accumulated to justify the first AVX2 check. The baseline already handles comparisons and simple reductions efficiently, so these accumulate more slowly than set checks. A short job can finish without a feature probe. The work estimate never grants permission to use AVX2.

With AVX2 enabled, the [set matcher](../src/command/bytes/class/avx2.rs) can check 32 to 128 bytes with overlapping reads from inside the view. Each byte contributes one bit. Longer searches check up to 64 bytes per step and reuse an in-bounds block for a partial ending. Count operations ignore repeated lanes.

One request amortizes a language bridge or pipe transfer. On x86-64 with AVX2, [the reducer](../src/command/bytes/fused.rs) shares loads across suitable operations on chunks of at least 32 KiB. It can count up to six different bytes per pass. It widens each byte counter after at most 255 contributions. Smaller chunks and other CPUs use the existing individual kernels. Searches still begin at the requested end. An empty count or a known range can [rule out a match](../src/command/bytes/batch.rs) for this chunk only.

[Set checks](../src/command/bytes/class/group.rs) share a vector load across up to four counts on AVX2 and NEON. For larger batches, it can cost less to tally the 256 byte values once and answer each count from that table. The choice depends on the processor, input length and number of independent counts. Adjacent repeated or complementary masks often need just one scan. With at least eight set checks, identical queries can also share work when they are far apart in the request. This applies to chunks of at least 512 bytes on x86-64 or 4 KiB elsewhere. Each check keeps its own position or running total.

For 256 to 4,095 bytes on x86-64, a [packed counter](../src/command/bytes/class/packed.rs) can check two to four independent sets in a single pass before AVX2 is available. It combines one row from each set into a 32-bit word. Each input byte selects a row and one bit in each of four lanes. Counts widen every 255 bytes, before a carry can reach a neighbour. A later call can switch to the vector implementation after both CPU and OS support are confirmed. The [timings](benchmarks/0.9.18.md#short-byte-checks) separate the first call from later calls in the same process.

For mixed masks, AVX2 can test each 8 KiB block for high bytes and share that decision across counts. A single high byte keeps the general lookup for its block. The table and any deductions about absent bytes expire after each block.

The WebAssembly fallback copies each block once when a batch includes a sum, XOR or count. It keeps searches separate when all the operations could finish near either end. Short buffers take a simpler path. Every invocation reads the current contents of the view.

If a single check usually finds the first byte, use the direct call. A batch that requests a sum must still read the entire input.

The [run detector](../src/command/bytes/runs.rs) looks for a short repeating pattern when a batch already needs multiple full scans. A sample only identifies a candidate. The code checks **every byte** of a proposed run, then combines counts and first and last positions in a [small table](../src/command/bytes/tally.rs). Varying headers, separators, changed bytes and partial endings still contribute. The table covers one part of one call. It never lets a later test reuse an earlier answer.

This helps with padded exports, generated rows and repeated fixtures. Random data can pay for an unsuccessful probe. A one-off search for a nearby delimiter can finish before building any table would help. Measure the actual mixture of inputs, including changed bytes. For exact equality use the comparison API.

On Arm builds with NEON, sums and byte counts use independent counters. A range search can exclude a whole 128-byte block by checking the smallest distance from its lower bound. If a match is possible, the original direction and exact position still apply. The packaged Linux SDK targets x86-64.

## Any language over a pipe

Start `aos ci reduce OP[,OP...] COUNT MAX_MIB` once. The bracketed part is optional. Use commas to request up to 32 answers per frame. Choose `sum`, `xor`, `or`, `and`, `count=BYTE`, `min`, `max`, a [range search](#range-search-contract) or a [byte set](#match-a-set-of-bytes). Send 1 to 1,048,576 frames, each limited to the requested 1 to 16 MiB. Prefix each frame with its unsigned four-byte length in big-endian order. There is no reference frame. A zero-length frame is valid.

The process replies immediately with the one-based frame number, one decimal integer per operation in the requested order and a newline. Fields are separated by a single space. Read each reply before the next write to avoid filling both pipes. Close stdin and require a successful exit. Truncation, oversized frames and trailing data fail the session even if earlier replies succeeded. The reader consumes the complete frame using a 64 KiB buffer.

On Linux, the first valid frame of at least 128 KiB triggers a single check of the reader's CPU affinity. With more than one CPU available to the reader, Agent OS can ask for [a larger input pipe](https://man7.org/linux/man-pages/man2/F_GETPIPE_SZ.2const.html), up to 256 KiB. It leaves larger inherited pipes alone. Single-CPU affinity, a refused request or a regular file keep the existing behavior. The request never changes frame limits or skips validation. CPU affinity indicates where the reader may run. It does not measure the writer's placement or the available CPU quota.

```sh
printf '\000\000\000\003A\000B\000\000\000\000' | aos ci reduce sum 2 1
# 1 131
# 2 0
printf '\000\000\000\003A\000B' | aos ci reduce first-out=32..126 1 1
# 1 2
printf '\000\000\000\003A\000B' | aos ci reduce sum,count=0,first-out=32..126 1 1
# 1 131 1 2
```

## Check the benefit

For a stream, compare [whole and fragmented writes](benchmarks/0.9.11.md#large-frames-over-a-pipe). Large individual writes worked best on the two-vCPU test host. For checks inside a program, start with [the batch measurements](benchmarks/0.9.10.md) for the time spent inside each test and the total cost of each job. Several full scans of large buffers benefited most. On short inputs or when a match is usually near the edge, try individual calls or the original method first.

Compare [byte searches](benchmarks/0.9.9.md#inside-javascript-and-typescript-tests) and [reductions](benchmarks/0.9.7.md) for JavaScript, TypeScript and ten other languages. The trials also checked outputs from 17 programs over a pipe.

Use the same runtime, test files, seeds, working set and CPU quota. Alternate the original and accelerated versions. Include a deliberately wrong expected result and an observable callback. Compare the time inside the operation, CPU time and whole-job time separately. Check the number of named tests and the failure identity in each run. Keep the ordinary path when it wins.
