---
name: native
description: Use when Ray must call a C library, handle pointers or C structs, receive callbacks from C, or share memory between processes (foreign, ffi, memory).
---

# C interop and shared memory

`rayline explain ffi`, `rayline doc ffi`, `rayline doc memory`. Full examples are in the Ray repository: `examples/foreign.ray`, `shared_memory.ray`, `window.ray`, `vulkan.ray`.

- `foreign function name(p: T): R from "c" as "symbol"`. `from` is a system library name without `lib`/`.so`, a path to a `.so`/`.a`, or `address`. Callers need `uses ffi`. No generics, no `fails`. Signatures are not checked against the library: a wrong one corrupts memory.
- C-only types, only in foreign declarations: `Signed8..64`, `Unsigned8..64`, `Float32`, `Pointer<T>`, `Address`, `UserData`, `Retained<..>`, `Value<T>`, `Array<T,n>`, `...`.
- `foreign type P { x: Signed32 }` is a C struct, passed by pointer (`Value<P>` by value). No fields means opaque, used as `Pointer<P>`. Variants make a union.
- `mutable x: T` is an out parameter, called with `mutable x`. `count: Unsigned64 = items.length` is filled in, not passed.
- Callbacks: a function-typed parameter plus a `UserData` parameter; Ray fills the data. Same thread only.
- `ffi.allocate<T>(n)` is manual memory: call `free()`.

```ray
import console
import ffi

foreign function strlen(text: Text): Unsigned64 from "c"

foreign type Timeval { seconds: Signed64, micros: Signed64 }

foreign function gettimeofday(mutable tv: Timeval, zone: Address?): Signed32 from "c"

foreign function qsort(mutable items: List<Integer>, count: Unsigned64 = items.length, size: Unsigned64, compare: (Pointer<Integer>, Pointer<Integer>, UserData) => Signed32, data: UserData) from "c" as "qsort_r"

function main() uses console, ffi {
  console.write(strlen("abc"))
  mutable tv = Timeval(seconds: 0, micros: 0)
  _ = gettimeofday(mutable tv, zone: none)
  console.write(tv.seconds > 0)
  mutable nums = [3, 1, 2]
  qsort(mutable nums, size: 8, compare: (a, b) => a.read() - b.read())
  console.write(nums)
  p = ffi.allocate<Integer>(2)
  p.write(5)
  console.write(p.read())
  p.free()
  address = ffi.symbol(library: "libm.so.6", name: "cos") or _ => none
  console.write(address != none)
}
```

## Shared memory

`import memory` (no permission, Linux only): `create(size)`, `map(descriptor)`, `copy`, `read(from:, to:)`, `write(offset:, bytes:)`, `close`. Pass descriptors to another process with `sendWithDescriptors`.

## Mistakes and real errors

| Written | Message |
|---|---|
| no `uses ffi` | `missing permission `ffi`` |
| `Signed32` in Ray code | ``Signed32` only exists at the C boundary` |
| `Int`, `String` | ``Int` cannot cross the foreign boundary: there is no C type for it` |
| returning `List<T>` | ``List<Signed64>` cannot cross the foreign boundary here` |
| `fails` on a foreign function | `foreign functions cannot fail` |
| no `from` | `a `foreign function` names its library` |
| `extern "C" { fn f() -> i32; }` | `Ray has no `->`` |
| value out of the C range, at run time | `the value does not fit the C integer` |
| shared memory out of bounds, at run time | `offset out of range` |
| wrong `from`, at build or run | `the C library `x` is not installed, or `from "x"` names it wrong` (`check` passes) |
