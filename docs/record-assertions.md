# Compare unordered records inside a test

Suppose an indexer returns file paths in completion order. If a test sorts two lists only to compare their contents, it can spend more CPU sorting than indexing. Check the original bytes with a prepared reference. Every call starts with a fresh allowance for each path. Emitting one twice cannot make up for another missing path.

| What the test needs | What to use |
| --- | --- |
| Guaranteed order, formatting or a sorting algorithm | Keep the ordered assertion. For stdout, use [`expect_stdout`](test-execution.md#check-binary-output-directly). |
| One collection on stdout per program | Set [`fixture_access`](test-execution.md#check-a-collection-without-sorting-it) to `expect_lines` or `expect_nul`. A program must also exit successfully. |
| Several byte buffers per test program | Start [one child](#use-a-pipe) for the batch, or load the [Linux library](#call-from-the-test-process) once. |
| Object collections already in memory | Time the native counter first. Conversion and copying can cost more than the comparison. |

## Decide what counts as a record

LF (byte 10) is the default. Choose NUL (byte 0) for paths containing newlines. Every record, including the last, must end with the chosen byte. An empty file is invalid as a reference. A single delimiter represents one empty record. CR, whitespace, invalid UTF-8 and the other separator are ordinary bytes. If your data may contain the chosen separator, use another unambiguous representation.

Supply 1–1,048,576 records of up to 65,536 bytes each before the terminator. Pick an integer limit of 1–16 MiB per buffer. It applies to the whole collection, including delimiters. The index rejects excessive collisions. Hashes choose candidate positions. **Every match checks the bytes** and spends the correct number of copies. Contiguous chunks can match together, even across a run of duplicates.

A mismatch points to the first byte of the unexpected, excess, too long or unfinished record in the actual data, counting from 1. If all supplied records matched but some were missing, the position is one past the end. Diagnostics never need to print the path itself.

### When only a few records move

For a prepared buffer, the library can prove that complete blocks have traded places or compare up to 32 displaced records per side. It checks all unchanged bytes and compares the displaced records exactly. Reversed sequences and long runs of the same record also have dedicated comparisons. If a shortcut cannot prove a match, the ordinary counter still checks the collection and locates the first failure. Keep the index across assertions to avoid rebuilding it. No result or record allowance carries over.

For a child process, the worker can retain a small output with interleaved duplicates when the bytes, counters and buffers fit the same 5 MiB allowance. It samples the prefix to decide whether to stream instead. An overflow still drains the pipe, counts all bytes and fails the check. The input format, exit status check and deadline stay the same.

### When results arrive out of order

For shuffled rows, the checker finds separators in blocks of 64 bytes and looks up several keys together. If the reference has interleaved duplicates of one width, the checker can instead step directly to each expected boundary. It verifies the separator and every byte of the key. A shorter record followed by a longer one still fails at the first incorrect row.

Generated fixtures sometimes repeat a complete sequence and finish partway through the next copy. A short prefix can suggest a period. The index uses a single cycle only after verifying every byte of the repetition, including the tail. It counts the extra copies contributed by that tail separately. This changes neither the input limits nor the handling of duplicates.

## Use a pipe

Run `aos ci assert-records COUNT MAX_MIB [--nul]` once for 1–1,048,576 assertions. Send a reference frame followed by exactly `COUNT` actual frames, then close stdin. Prefix each frame with its byte length as a four-byte unsigned big-endian integer. Send raw bytes immediately after the prefix.

The child replies `ready 1` after setup, then `ok ID` or `different ID POSITION` in order. IDs start at 1. A mismatch doesn't prevent later checks. Any mismatch, invalid framing, extra bytes or setup failure makes the whole session exit unsuccessfully. Keep a timeout for the child and check both the replies and the exit status.

```python
import subprocess

expected = b"a\nb\0c\0c\0"
outputs = [b"c\0a\nb\0c\0", b"c\0c\0a\nb\0"]

def frame(data):
    return len(data).to_bytes(4, "big") + data

result = subprocess.run(
    ["aos", "ci", "assert-records", str(len(outputs)), "1", "--nul"],
    input=frame(expected) + b"".join(map(frame, outputs)),
    capture_output=True, timeout=15,
)
if result.returncode or result.stdout != b"ready 1\nok 1\nok 2\n":
    raise AssertionError((result.stdout, result.stderr))
```

This example fits in memory. For larger batches write and flush one frame, read its reply, then send the next. Drain stderr concurrently or inherit it. Close stdin after the last frame and wait for exit. Writing the entire batch before reading any replies can deadlock on a full pipe.

## Call from the test process

Use the [JavaScript, TypeScript or Python binding](json-assertions.md#javascript-typescript-and-python) if available. Resolve the same SDK once. Pass `delimiter` 0 for NUL or 10 for LF, the default. Keep the final delimiter.

```js
const { execFileSync } = require('node:child_process')
const sdk = JSON.parse(execFileSync('aos', ['ci', 'sdk'], { encoding: 'utf8' }))
const { records } = require(sdk.checks.node)
const expected = records(Buffer.from('a\nb\0c\0c\0'), { delimiter: 0 })
try {
  expected.assertEqual(Buffer.from('c\0a\nb\0c\0'))
} finally {
  expected.close()
}
```

```python
import subprocess
import sys

sdk = subprocess.check_output(["aos", "ci", "sdk", "--include"], text=True).strip()
sys.path.insert(0, sdk)
from aos_checks import records

with records(b"a\nb\0c\0c\0", delimiter=0) as expected:
    expected.assert_equal(b"c\0a\nb\0c\0")
```

### Direct C interface

The x86-64 and ARM64 Linux bundles export the functions in [`aos_records.h`](../os/runtime/ci/aos_records.h). Get the header and library from `aos ci sdk` under `records`. The [JSON checker](json-assertions.md) shares the same library to keep existing applications compatible. Resolve the path once per process.

```python
import ctypes as c
import subprocess

path = subprocess.check_output(["aos", "ci", "sdk", "--records-library"], text=True).strip()
lib = c.CDLL(path)
handle, size, word, buf = c.c_uint64, c.c_size_t, c.c_uint32, c.c_char_p
start = lib.aos_records_open_v1
start.argtypes, start.restype = [buf, size, word, word], handle
check = lib.aos_records_check_v1
check.argtypes, check.restype = [handle, buf, size], size
close = lib.aos_records_close_v1
close.argtypes, close.restype = [handle], c.c_int32

expected = b"a\nb\0c\0c\0"
plan = start(expected, len(expected), 1, 0)
if not plan:
    raise RuntimeError("record setup failed")
try:
    for output in (b"c\0a\nb\0c\0", b"c\0c\0a\nb\0"):
        position = check(plan, output, len(output))
        if position == size(-1).value:
            raise RuntimeError("invalid call or failed comparison")
        if position:
            raise AssertionError(f"record starting at byte {position}")
finally:
    if close(plan):
        raise RuntimeError("invalid record handle")
```

- Call `open` with a non-null, readable range in a single allocation. The checker copies the reference and returns a nonzero handle, or zero on error. Use delimiter 10 for LF or 0 for NUL. Give explicit lengths even when a language uses C strings.
- `check` borrows the actual bytes until it returns. Keep them immutable and readable for that call. Zero means equal, `SIZE_MAX` signals an error and any other value is a mismatch position. A non-null empty result is a mismatch. A null pointer or oversized buffer is a call error. Use trusted native bindings. The library cannot validate an arbitrary address and the comparison isn't constant time.
- Share the handle only within one loaded library and process. Concurrent checks have private counts. Close each handle once. Calls already holding a reference can finish after close. Later calls fail, including calls with a JSON handle.
- Budget up to 24 MiB for the index in addition to the reference copy, and up to 5 MiB of working memory per concurrent check, plus your program and its own buffers. Pipe sessions also hold one actual frame. Setup and each comparison have separate 60-second processing limits. Set a job deadline as well, since blocked I/O is outside these limits.

See [the measurements across eight languages](benchmarks/0.9.6.md) for examples where direct comparison, a pipe or the library wins. Before switching, measure preparation, passing checks, deliberately incorrect data, and the complete job at the same CPU allocation. Compare against both sorting and a native frequency map. Keep direct byte equality when the bytes usually match and a single comparison is enough.
