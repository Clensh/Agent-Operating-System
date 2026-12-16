# Call the byte SDK from a test program

Each example checks the same 65,537-byte buffer. The only nonzero byte is 255 at offset 123. Check that the zero count is 65,536 and the first value outside the ASCII range is at one-based position 124. The count takes an explicit length. A zero in the middle never ends the input.

These examples target the complete Agent OS x86-64 Linux release. In a trusted checkout, enable [`native_bytes`](native-bytes.md) for the step or set the directory once in a terminal.

```sh
AOS_BYTES_SDK=$(aos ci sdk --include) || exit 1
export AOS_BYTES_SDK
```

Use only the SDK from the trusted release. Keep the memory initialized, private and unchanged for the duration of a call. The [C header](../os/runtime/ci/aos_bytes.h) defines all eleven operations and the error value. Where a binding needs a number, 4 selects count and 0 is the target byte. Operation 17 finds the first byte outside the inclusive interval. Its argument is `(lo << 8) | hi`, which is 127 for the range 0 through 127. The examples check a known value, so they also fail on an error return. When using computed results, reject `UINT64_MAX` or its signed representation, −1, before comparing.

For several properties of the same input, a binding can use [one mixed call](native-bytes.md#mix-numeric-range-and-set-checks). Look up `byte_program` in `aos ci sdk` and keep the individual calls as a fallback. Without an FFI, send the same list to [`aos ci reduce`](native-bytes.md#any-language-over-a-pipe) or have the runner [check stdout directly](test-execution.md#check-properties-of-a-binary-stream).

Save each example under the indicated name in an empty working directory. For [Node, TypeScript, Python, C or any language using standard streams](native-bytes.md), start with the main guide.

## C++

Save as `check.cpp`. Compile with `c++ -O3 -I"$AOS_BYTES_SDK" check.cpp "$AOS_BYTES_SDK/aos_bytes.o" -o check` and run `./check`.

```cpp
#include <aos_bytes.h>
#include <vector>

int main() {
    std::vector<uint8_t> data(65537, 0);
    data[123] = 255;
    auto zeros = aos_reduce_bytes_v1(data.data(), data.size(), AOS_COUNT, 0);
    auto pos = aos_reduce_bytes_v1(data.data(), data.size(), AOS_FIRST_OUT, 127);
    return zeros == 65536 && pos == 124 ? 0 : 1;
}
```

## Rust

Save as `check.rs`. Compile with `rustc --edition 2024 -O check.rs -C "link-arg=$AOS_BYTES_SDK/aos_bytes.o"` and run `./check`. Limit the [external function](https://doc.rust-lang.org/reference/items/external-blocks.html) to an immutable slice.

```rust
unsafe extern "C" {
    fn aos_reduce_bytes_v1(data: *const u8, len: usize, op: u32, arg: u32) -> u64;
}

fn scan(data: &[u8], op: u32, arg: u32) -> u64 {
    // SAFETY: The slice lives for the call and the SDK retains no pointer.
    unsafe { aos_reduce_bytes_v1(data.as_ptr(), data.len(), op, arg) }
}

fn main() {
    let mut data = vec![0; 65537];
    data[123] = 255;
    assert_eq!(scan(&data, 4, 0), 65536);
    assert_eq!(scan(&data, 17, 127), 124);
}
```

## Go

Save as `check.go`. The [cgo call](https://pkg.go.dev/cmd/cgo#hdr-Passing_pointers) borrows a byte slice with no Go pointers. Run `CGO_ENABLED=1 CGO_CFLAGS="-I$AOS_BYTES_SDK" CGO_LDFLAGS="-L$AOS_BYTES_SDK -l:libaos_bytes.so.1 -Wl,-rpath,$AOS_BYTES_SDK" go run check.go`.

```go
package main

// #include "aos_bytes.h"
import "C"
import "unsafe"

func main() {
    data := make([]byte, 65537)
    data[123] = 255
    ptr, n := unsafe.Pointer(unsafe.SliceData(data)), C.size_t(len(data))
    zeros := C.aos_reduce_bytes_v1(ptr, n, C.AOS_COUNT, 0)
    pos := C.aos_reduce_bytes_v1(ptr, n, C.AOS_FIRST_OUT, 127)
    if zeros != 65536 || pos != 124 {
        panic("wrong byte count or position")
    }
}
```

## Swift

Save as `check.swift`. Compile with `swiftc -O -import-objc-header "$AOS_BYTES_SDK/aos_bytes.h" check.swift "$AOS_BYTES_SDK/aos_bytes.o" -o check` and run `./check`. The pointer is valid only inside the closure.

```swift
var data = [UInt8](repeating: 0, count: 65537)
data[123] = 255
data.withUnsafeBytes { bytes in
    let zeros = aos_reduce_bytes_v1(bytes.baseAddress, bytes.count, 4, 0)
    let pos = aos_reduce_bytes_v1(bytes.baseAddress, bytes.count, 17, 127)
    precondition(zeros == 65536 && pos == 124)
}
```

## C#

Save as `Check.cs`. Run `dotnet run --file Check.cs -c Release` with the .NET 10 SDK. The [file-based app](https://learn.microsoft.com/en-us/dotnet/core/sdk/file-based-apps) disables native publication to avoid a compiler package download and registers one [resolver](https://learn.microsoft.com/en-us/dotnet/standard/native-interop/native-library-loading) for its own assembly. Integrate with the existing resolver when a project already has one.

```csharp
#:property PublishAot=false
using System;
using System.IO;
using System.Runtime.InteropServices;

var sdk = Environment.GetEnvironmentVariable("AOS_BYTES_SDK")
    ?? throw new InvalidOperationException("Set AOS_BYTES_SDK");
NativeLibrary.SetDllImportResolver(typeof(Program).Assembly, (name, _, _) =>
    name == "aos_bytes" ? NativeLibrary.Load(Path.Combine(sdk, "libaos_bytes.so.1")) : IntPtr.Zero);
var data = new byte[65537];
data[123] = 255;
if (Scan(data, (nuint)data.Length, 4, 0) != 65536 ||
    Scan(data, (nuint)data.Length, 17, 127) != 124)
    throw new Exception("Wrong byte count or position");

[DllImport("aos_bytes", EntryPoint = "aos_reduce_bytes_v1", CallingConvention = CallingConvention.Cdecl)]
static extern ulong Scan([In] byte[] data, nuint len, uint op, uint arg);
```

## Ruby

Save as `check.rb` and run `ruby check.rb`. Freeze the binary string before passing it to Fiddle.

```ruby
require "fiddle"

lib = Fiddle.dlopen(File.join(ENV.fetch("AOS_BYTES_SDK"), "libaos_bytes.so.1"))
scan = Fiddle::Function.new(lib["aos_reduce_bytes_v1"],
  [Fiddle::TYPE_VOIDP, Fiddle::TYPE_SIZE_T, Fiddle::TYPE_INT, Fiddle::TYPE_INT],
  Fiddle::TYPE_LONG_LONG)
data = "\x00".b * 65537
data.setbyte(123, 255)
data.freeze
raise "wrong byte count" unless scan.call(data, data.bytesize, 4, 0) == 65536
raise "wrong position" unless scan.call(data, data.bytesize, 17, 127) == 124
```

## PHP

Save as `check.php` and run `php check.php` on a CLI with [FFI](https://www.php.net/manual/en/ffi.cdef.php) available. Use the stream command when the runtime disables FFI.

```php
<?php
$sdk = getenv("AOS_BYTES_SDK") ?: throw new RuntimeException("Set AOS_BYTES_SDK");
$scan = FFI::cdef("uint64_t aos_reduce_bytes_v1(const char *, size_t, uint32_t, uint32_t);",
    $sdk . "/libaos_bytes.so.1");
$data = str_repeat("\0", 65537);
$data[123] = "\xff";
if ($scan->aos_reduce_bytes_v1($data, strlen($data), 4, 0) !== 65536 ||
    $scan->aos_reduce_bytes_v1($data, strlen($data), 17, 127) !== 124) {
    throw new RuntimeException("Wrong byte count or position");
}
```

## Java

Save the class as `Check.java` and the small [JNI](https://docs.oracle.com/en/java/javase/21/docs/specs/jni/functions.html) bridge as `check.c`. The VM may copy array elements. Release the array on every successful acquisition.

```java
public final class Check {
    private static native long scan(byte[] data, int op, int arg);

    public static void main(String[] args) {
        System.load(args[0]);
        byte[] data = new byte[65537];
        data[123] = (byte) 255;
        if (scan(data, 4, 0) != 65536 || scan(data, 17, 127) != 124)
            throw new AssertionError("wrong byte count or position");
    }
}
```

```c
#include "Check.h"
#include "aos_bytes.h"

JNIEXPORT jlong JNICALL Java_Check_scan(JNIEnv *env, jclass type, jbyteArray data,
                                         jint op, jint arg) {
    (void)type;
    if (!data) return -1;
    jsize n = (*env)->GetArrayLength(env, data);
    if (!n) {
        uint64_t empty = aos_reduce_bytes_v1(NULL, 0, (uint32_t)op, (uint32_t)arg);
        return empty == UINT64_MAX ? -1 : (jlong)empty;
    }
    jbyte *p = (*env)->GetByteArrayElements(env, data, NULL);
    if (!p) return -1;
    uint64_t value = aos_reduce_bytes_v1(p, (size_t)n, (uint32_t)op, (uint32_t)arg);
    (*env)->ReleaseByteArrayElements(env, data, p, JNI_ABORT);
    return value == UINT64_MAX ? -1 : (jlong)value;
}
```

Use the headers from the same JDK as `javac`.

```sh
jdk=$(dirname "$(dirname "$(readlink -f "$(command -v javac)")")")
javac -h . Check.java
cc -O3 -fPIC -shared -I"$jdk/include" -I"$jdk/include/linux" -I"$AOS_BYTES_SDK" \
    check.c "$AOS_BYTES_SDK/aos_bytes.o" -o libcheck.so
java Check "$PWD/libcheck.so"
```

For all clients, compare with the current language implementation using the same data. The [measurement tables](benchmarks/0.9.7.md#ten-more-languages) include small buffers, native compiler optimizations and the cost of starting each process.
