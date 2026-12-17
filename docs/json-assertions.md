# Check serialized JSON in a test

Use this when an API, exporter or code generator already produces UTF-8 bytes and your contract allows different field order and whitespace. The checker validates the reference once, then compares every result against it. It can skip a whole subtree once it has verified **every byte** in that subtree. Hashes narrow the search for a field. Each name still needs an exact match.

Large exports with different formatting can use a bounded vector comparison. The [12-language results](benchmarks/0.9.30.md) show how the gain changes for identical bytes, reordered fields and altered values. Use the same assertion API on all CPUs.

In the [eight-language measurements](benchmarks/0.9.5.md), checking a package in process took 10.46 µs at the median. A pipe took 50.91 µs. Byte-identical documents favored a direct comparison. Time your project with both a passing response and a deliberately changed field before adopting a new check.

| Starting point | Check |
| --- | --- |
| Both values are already objects in your program | Compare them there. Serializing adds work. |
| Output must be byte-identical, including formatting | Use native byte equality or [`expect_stdout`](test-execution.md#check-binary-output-directly). |
| A command writes one JSON document | Use [`expect_json`](#one-document-per-command). |
| A running test program makes many comparisons, with common or distinct expected values | Try [`aos ci assert-json`](#one-session-for-many-assertions). Measure each reply and the whole run. |
| Frequent small comparisons in a trusted process with a C interface | Use the [in-process SDK](#in-process-checks-on-linux). |

## What has to match

- Supply one complete [JSON text](https://www.rfc-editor.org/rfc/rfc8259.html#section-2) per document. Outside strings only space, tab, CR and LF count as whitespace. Reject BOMs, invalid UTF-8, raw control characters in strings, lone surrogate escapes, trailing tokens and partial documents.
- Object fields can move. Every key must occur exactly once in its object. `"a"` and `"\u0061"` name the same field. Strings compare after decoding escapes, with no case folding or Unicode normalization.
- Arrays keep their order and multiplicity. Types must match. **Number spelling matters**. `1`, `1.0`, `1e0` and `true` are distinct. So are `0` and `-0`. Large numbers never pass through floating point.
- Both the reference and each result must fit the declared limit of 1–16 MiB. Allow at most 64 nested containers, 1,048,576 values including containers, 1 MiB between a string's quotes before decoding, and 65,536 pending keys across the objects open during reference indexing. An object with more than 32 names sharing one internal hash is rejected. In these cases use a smaller independent fixture or an application-specific check.

## What a check does

Agent OS validates UTF-8, JSON syntax, duplicate names and limits while building the reference index. Repeated comparisons reuse only the reference. Every outcome still depends on the bytes supplied by that test.

For large arrays, a verified common byte prefix can cover many complete values. The matcher jumps to the last complete value, verifies the next delimiter and checks the changed section normally. A longer number, an extra comma, a duplicate escaped name or a truncated last value must still fail. Nested arrays use four bytes per block of 64 children in the existing index budget. Flat arrays need no extra offsets. These paths are shared by `expect_json`, the framed command and the language bindings.

For a large, densely reformatted document, the checker can compare 64 bytes at a time. It keeps spaces inside strings and requires a separator next to each run of whitespace between tokens. For example, `[1, 2]` matches `[1,2]`. The invalid input `[1 2]` still fails against `[12]`. When both documents use formatting, the checker keeps a small window of significant bytes. It never writes a second copy of the complete document.

This path is automatic on supported x86-64 and ARM64 CPUs. If it cannot prove equality, the ordinary matcher checks the original input. That preserves key reordering, equivalent string escapes and the byte position on failure. No compiler flags, environment changes or additional services are required.

## Measure your own export

Choose two verified Linux bundles with different JSON libraries. This driver runs each bundle’s `aos` command and imports its Python binding, so both bundles must be trusted. Give it a reference and an actual result that should match. Each file can be up to 16 MiB.

```sh
python3 -IB scripts/benchmark-json /path/to/old/bin/aos /path/to/new/bin/aos \
  expected.json actual.json --rounds 8 --repeats 32 > local-checks.jsonl
```

The [driver](../scripts/benchmark-json) prepares one reference per round, rejects a truncated control and checks the supplied result before starting the timer. A mismatch fails the run. `prepare_ns` measures preparation. `checks_ns` and `checks_cpu_ns` cover all repetitions with Python binding overhead and exclude file reads. Divide those two by `repeats` for the cost per check. Compare matching cycles, exclude warm-up cycle −1 and keep the library digests. The driver alternates which build runs first.

See [seven input layouts in 12 languages](benchmarks/0.9.24.md#serialized-json) for separate timings inside the checks and across whole processes.

## One document per command

This complete `.aos/ci.json` compares two implementations to one reviewed reference. Both programs must exit successfully. They can write diagnostics to stderr.

```json
{
  "version": 1,
  "steps": [{
    "id": "catalog",
    "memory_mib": 166,
    "threads": "auto",
    "suite": {
      "fixture": {"path": "tests/catalog.json", "max_mib": 1},
      "case_memory_mib": 64,
      "cases": [
        {"id": "cli", "argv": ["./catalog", "--json"], "fixture_access": "expect_json"},
        {"id": "node", "argv": ["node", "export.mjs"], "fixture_access": "expect_json"}
      ]
    }
  }]
}
```

An output check needs one `argv` and no reporter. Its stdout goes only to the checker, and the command receives no `AOS_FIXTURE`. The reference may also be [generated once](test-execution.md#share-an-input-without-sharing-writes). In a mixed suite, bytes and ordinary fixture readers or writers can use the same reference. LF and NUL indexes require separate suites.

Run `aos ci plan` first. For static groups, `suite.json_check` gives the shared and per-group reservations. Add the shared amount to scratch space, then include the stream allowance with **each** concurrent group's memory. The example needs 22 + 2 × (64 + 8) = 166 MiB to fit both groups. Discovery applies the same checks before running a generator.

| Limit in MiB | Shared MiB | Additional MiB per group |
| ---: | ---: | ---: |
| 1 | 22 | 8 |
| 2 | 37 | 9 |
| 4 | 47 | 11 |
| 8 | 58 | 15 |
| 16 | 74 | 23 |

Inspect `suite.fixture.json_index` for the number of values and fields. Each completed `stdout_check` includes both byte counts and `first_difference`. It is null on success. A failure reports a one-based position in the actual bytes where the check failed. For example, a bad string can point to its opening quote. An early EOF can point just past the last byte. An oversized result points one byte beyond the limit. The worker drains oversize output so a producer can clean up. Output and reference content stay out of the report. Stderr follows the normal log policy.

## One session for many assertions

Launch `aos ci assert-json COUNT MAX_MIB` once from a test program. It uses stdin and stdout only for the protocol. No network service, cache or native binding is needed. Budget the helper in the application's group memory, including the shared and one stream allowance above. The enclosing test still needs its usual deadline.

By default the reference is the expected value for every assertion. For **different expected results**, append `--sequence`. The reference must then be an array of exactly `COUNT` entries in test order. For example, with `aos ci assert-json 2 1 --sequence` send `[{"id":7},{"id":11}]` first, then `{"id":7}` and `{"id":11}` as separate frames. The whole reference must fit the declared limit.

1. Choose `COUNT` from 1 to 1,048,576 and `MAX_MIB` from 1 to 16. The count excludes the reference.
2. Send the reference, then one frame per assertion. A frame is a four-byte unsigned **big-endian** byte count followed by exactly that many bytes. Flush after each frame. There is no delimiter after the body.
3. Require the line `ready 1` after the reference. For each document read one line before sending the next. Require `ok N` where `N` starts at 1. A failure responds with `different N BYTE` and the session can keep checking. Every line ends with LF.
4. Close stdin and verify the exit status. Missing or extra frames, malformed lengths, a rejected reference or any failed check produce a nonzero exit. An earlier failure survives later successes. Budget up to 60 seconds for an individual comparison. The helper waits for input between frames and for EOF after the last reply.

This Python example checks every reply, including its sequence number. It accepts a list of serialized responses and compares them one at a time. Use the same framing from any language with child-process pipes.

```python
from subprocess import PIPE, Popen


def check_exports(reference, responses, sequence=False):
    command = ["aos", "ci", "assert-json", str(len(responses)), "1"]
    if sequence:
        command.append("--sequence")
    with Popen(command, stdin=PIPE, stdout=PIPE) as child:
        def submit(data):
            child.stdin.write(len(data).to_bytes(4, "big"))
            child.stdin.write(data)
            child.stdin.flush()
            return child.stdout.readline()

        try:
            if submit(reference) != b"ready 1\n":
                raise AssertionError("reference rejected")
            for index, data in enumerate(responses, 1):
                reply = submit(data)
                if reply != f"ok {index}\n".encode():
                    raise AssertionError((index, reply))
            child.stdin.close()
            if child.wait(timeout=10):
                raise AssertionError("session failed")
        finally:
            if child.poll() is None:
                child.kill()
```

Keep the framework's own assertions for business rules, different expected values, ordering requirements and numeric tolerances. For very small documents or byte-identical results the transfer itself can take longer than a local comparison.

## In-process checks on Linux

Small replies can take longer to send across a pipe than to verify. The signed Linux runners for x86-64 and ARM64 include a native helper for hosts with glibc. Resolve its **absolute path** once from the same trusted installation as your CLI. Keep native loading disabled where the runtime or project forbids it.

```sh
aos ci sdk --json-library
aos ci sdk --include
```

The [measurements for 12 languages](benchmarks/0.9.13.md) include setup costs, short inputs and byte-identical exports. If the test already has two decoded objects, compare those directly.

### JavaScript, TypeScript and Python

Use `aos ci sdk` once to locate the bindings in a trusted, installed release. They check serialized bytes directly. Opt in only when the comparison rules above match your test. Existing test assertions keep their own semantics.

```js
const { execFileSync } = require('node:child_process')
const sdk = JSON.parse(execFileSync('aos', ['ci', 'sdk'], { encoding: 'utf8' }))
const { json } = require(sdk.checks.node)
const expected = json(Buffer.from('[{"x":1,"y":0},false]'), { count: 2 })
try {
  expected.assertEqual(Buffer.from('{"y":0, "x":1}'), 1)
  expected.assertEqual(Buffer.from('false'), 2)
} finally {
  expected.close()
}
```

```python
import subprocess
import sys

sdk = subprocess.check_output(["aos", "ci", "sdk", "--include"], text=True).strip()
sys.path.insert(0, sdk)
from aos_checks import json

with json(b'{"x":1,"y":0}') as expected:
    expected.assert_equal(b'{"y":0, "x":1}')
```

- In TypeScript, import `json`, `records` and `type Reference` from `aos_checks.cjs` using a static path to the SDK. Keep the adjacent `aos_checks.d.cts` declaration. The [strict compile and execution check](../scripts/qa/checks_api.cts) uses a temporary `sdk` link to the installed directory.
- Node accepts attached, unshared `Uint8Array` views including `Buffer`. Keep native add-ons enabled for this API. Python accepts immutable `bytes`. Use a fresh process for each Python worker or import the module after forking. Handles cannot move between workers. The Python check still runs under `-O`.
- Omit `count` and the index for a single document. With `count`, supply an array of exactly that size and a one-based index on each call. The test runner must still exercise every intended case. Set `maxMiB` in Node or `max_mib` in Python to raise the default 1 MiB limit, up to 16 MiB.
- `firstDifference` and `first_difference` return `null` and `None` respectively on equality. A mismatch returns the one-based byte position. Invalid calls, closed references and exceeded limits throw. Use the assertion methods above to fail the test directly. Close each reference when done. Repeated close is safe.
- Both bindings also support [unordered records](record-assertions.md#call-from-the-test-process). Other runtimes can use the C entry points below or the [pipe protocol](#one-session-for-many-assertions).

### Direct C interface

The [C header](../os/runtime/ci/aos_json.h) is the API contract. A language with a [C-compatible interface](https://doc.rust-lang.org/reference/linkage.html#linkcdylib) can load the same functions. In Node.js 26.15, [`node:ffi`](https://nodejs.org/api/ffi.html) is experimental. The pipe option requires no special runtime features.

- `aos_json_open_v1` copies the reference. Pass 0 for the count to reuse one document, or a positive count for an array of exactly that many documents. Zero **returned** means setup failed. Allow the shared index budget above. A sequence adds four bytes per entry.
- `aos_json_check_v1` uses index 0 for a single document and 1 through count for an array. Tests can run in any order, including concurrently. Require zero for a pass. A positive offset is a mismatch and `SIZE_MAX` signals an invalid request or failed check. The harness must enforce coverage and release the handle. Each simultaneous check has its own scratch space.
- Keep every pointer readable and its bytes unchanged until the call returns. Native code cannot validate arbitrary addresses. Don't pass handles between processes, load untrusted libraries or unload a library with active calls. `aos_json_close_v1` returns zero once. A lookup after close fails. A call that already acquired the reference can finish. No results persist.
- For small batches, [`subprocess.run(input=...)`](https://docs.python.org/3/library/subprocess.html#subprocess.run) also works with the pipe protocol. Supply the reference and all framed responses together. Capture both streams, check the exit code and require the complete list of reply lines, including `ready 1`. This avoids a round trip for each test. Budget the combined bytes and replies, and always drain stdout while writing a batch.

This example uses Python [`ctypes`](https://docs.python.org/3/library/ctypes.html). It loads the helper once. The caller supplies immutable byte strings. It checks each result against a different entry in the reference array.

```python
import ctypes as c
import subprocess

path = subprocess.check_output(["aos", "ci", "sdk", "--json-library"], text=True).strip()
lib = c.CDLL(path)
prepare, check, close = lib.aos_json_open_v1, lib.aos_json_check_v1, lib.aos_json_close_v1
prepare.argtypes = [c.c_void_p, c.c_size_t, c.c_uint32, c.c_uint32]
prepare.restype = c.c_uint64
check.argtypes = [c.c_uint64, c.c_uint32, c.c_void_p, c.c_size_t]
check.restype = c.c_size_t
close.argtypes = [c.c_uint64]
close.restype = c.c_int32


def check_responses(reference_array, responses):
    if not responses:
        raise ValueError("no test responses")
    token = prepare(reference_array, len(reference_array), 1, len(responses))
    if not token:
        raise ValueError("invalid reference or count")
    try:
        for index, data in enumerate(responses, 1):
            value = check(token, index, data, len(data))
            if value == c.c_size_t(-1).value:
                raise RuntimeError(f"check {index} failed to run")
            if value:
                raise AssertionError(f"response {index} differs at byte {value}")
    finally:
        if close(token):
            raise RuntimeError("handle could not be released")
```
