---
name: effects
description: Use when Ray code can fail or touches the outside world (files, network, console, environment, processes). Covers fails, try, or, match on errors, uses permissions and granting them to dependencies.
---

# Errors and permissions

`rayline guide errors`, `rayline guide permissions`, `rayline explain error`, `rayline explain permission`, `rayline audit` (what the program can touch).

A signature declares both: `fails E` (one error type) then `uses perms`. A call that can fail must be handled: `try` propagates, `or` replaces, `match` handles.

```ray
import console
import files

type LoadError = Empty | Unreadable(message: Text)

function load(path: Text): Text fails LoadError uses files("data") {
  if path == "" {
    fail Empty
  }
  return try files.read(path) or e => fail Unreadable(message: e.message)
}

function main() uses console, files("data") {
  text = load("data/a.txt") or _ => "default"
  match load("data/b.txt") {
    body: Text => console.write(body)
    Empty => console.write("empty")
    Unreadable(message) => console.write(message)
  }
  console.write(text)
}
```

- `or` alone is for `none`. For a failure it needs the error: `call() or _ => value`.
- After `try`, `or` converts the error and only `fail ...` may follow.
- `match` takes the call directly, without `try`. The success arm is `name: Type`.
- `panic` is not error handling: it exits 101.

## Permissions

`console`, `files`, `network`, `listen`, `environment`, `process`, `clock`, `random`, `ffi`. Callers declare what they call, so `main` lists everything. Narrow with `files("data")`, `network("api.example.com")`, `process("git")`. Literal targets are checked when compiling; computed ones at run time (exit 102).

A declared permission nobody uses is silent in `check`; `rayline audit` reports it. Dependencies get nothing unless `allow` grants it (`ray:packages`).

## Mistakes and real errors

| Written | Error |
|---|---|
| fallible call left unhandled, or `f() or 1` | `this call can fail` |
| `try` in a function without `fails` | `this function does not declare that it fails with `E`` |
| `try` on another error type | `the error is `files.Error` but the function fails with `E`` (use `or fail Variant(...)`) |
| `f()?` | `Ray has no `condition ? a : b`` |
| `try { } catch` | `Ray has no `try { } catch`` |
| `throw` | `Ray has no exceptions` |
| `fails A \| B` | `a function has one error type` (declare a union) |
| `try f() or 1` | `expected `fail`` |
| `match try f()` with error arms | ``match` handles errors itself: remove `try`` |
| `type E = Bad` | `the type `Bad` does not exist` (write `type E = \| Bad`) |
| arm missing | `incomplete `match`: missing Bad` |
| no `uses` | `missing permission `console`` |
| literal outside the scope | `missing permission `files("other/x")`` |
| `uses fs` | `there is no permission `fs`` |
| `uses` before `fails` | ``fails` goes before `uses`` |
| computed path outside the scope, at run time | `no permission to use the file `other`` |
