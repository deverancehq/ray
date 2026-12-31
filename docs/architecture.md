# Architecture

```
.ray ─ syntax ─ check ─ hir ─ codegen ─ LLVM IR ─ clang ─ binary
                                                     └ runtime (C)
```

| Crate | Knows about | Does not know about |
|---|---|---|
| `source` | files, positions, diagnostics | the language |
| `syntax` | text to tree | types |
| `format` | style | types |
| `hir` | typed program and last-use analysis | syntax, LLVM |
| `check` | names, types, errors, permissions | LLVM, disk |
| `library` | the libraries, written in Ray | the compiler |
| `codegen` | reference ownership, LLVM IR | syntax, permissions |
| `runtime` | memory, collections, JSON, HTTP, tasks | the compiler |
| `project` | manifest, workspaces, packages, hooks | types, LLVM |
| `lsp` | the editor protocol, on top of the checker | codegen, the runtime |
| `compiler` | checked programs, LLVM IR, clang | commands, projects, editors |
| `toolchain` | the `rayline` commands, projects, formatting | codegen, LLVM |

## Contracts

The criterion is balanced coupling: what shares a lot of knowledge lives together; what is distant or volatile meets through a small contract.

- **`check` to `codegen`: `hir`.** The backend never sees the syntax tree. Changing the syntax does not touch the backend.
- **`codegen` to `runtime`: a C ABI.** Every value takes 64 bits; type descriptors say how to release, compare, show and decode. A new data type needs no specific code.
- **`project` to `check`: `Input`.** The checker does not read the disk.

`codegen` and `runtime` share the memory layout of objects (`crates/runtime/c/ray.h`). That strong coupling is deliberate: they change together.

## Generics and functions

Generics are resolved entirely in `check`: each set of types becomes an ordinary function and type in `hir`, so `codegen` knows nothing about them. An anonymous function becomes an ordinary function whose captures are trailing parameters; its value is a record of code and captures.

The libraries, list methods included, are Ray files in `crates/library/ray`, compiled like any module. A `native function` has a signature and no body: it calls the C symbol `ray_<library>_<name>`, with the allowed hosts and type descriptors it needs. The compiler knows nothing about any one library, except `.json<T>()`.

## The language server

The checker fills an index of what every name means only when an editor asks (`ray_check::analyse`); compiling does not pay for it. Completion writes a marker at the cursor, closes the line so it parses, and lets the checker list what it sees there. Renames and refactorings are applied in memory first and offered only if the program still checks.

## Memory

Every reference has one owner: a variable, a temporary or a collection. Early exits release every slot of the function (emptying a slot sets it to zero). `hir/moves.rs` marks the last use to transfer instead of copy, and writes copy only when there is more than one owner.

## Decisions

- **Textual LLVM IR and `clang`** instead of linking LLVM: no `llvm-devel` and no dependency on its version. Cost: one more process.
- **The counter is always atomic.** Simple and correct with `parallel`. Can be optimised.
- **Last-use analysis is conservative inside loops.**
