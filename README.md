# Ray

A language compiled to native binaries and designed for agents. Toolchain: **Rayline**.

```ray
function main() uses console {
  print("hello")
}
```

- What can fail (`fails`) or touch the system (`uses`) is in the signature.
- No `null`, exceptions, classes or memory annotations.
- Generics, anonymous functions, `match` as a value, constants and methods.
- Libraries written in Ray: files, HTTP client and server, TCP with TLS, JSON, time, cryptography and more.
- Every compiler error says how to fix it, also as JSON.

The language reference is in [SPEC.md](SPEC.md) and the architecture in [docs/architecture.md](docs/architecture.md).

## Install

Needs Linux, `clang` and Rust. `git` for dependencies and `libcurl` for `http` and OpenSSL for `crypto` and TLS.

```bash
cargo install --locked --path crates/toolchain
```

## Use

```bash
rayline new hello
```

```bash
cd hello && rayline run
```

`rayline help` lists the commands.

## Editor

`rayline lsp` serves any editor. For VS Code, see [editors/vscode](editors/vscode/README.md).

## Develop

```bash
cargo test
```

The programs in `tests/programs` are compiled and run with AddressSanitizer and a leak detector; those in `tests/rejected` must fail with the code on their first line.

Useful variables: `RAYLINE_CACHE`, `RAYLINE_SANITIZE`, `RAY_LEAKCHECK`.
