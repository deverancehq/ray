# Ray

A language compiled to native binaries and designed for agents. Toolchain: **Rayline**.

```ray
import console

function main() uses console {
  console.write("hello")
}
```

- What can fail (`fails`) or touch the system (`uses`) is in the signature.
- No `null`, exceptions, classes or memory annotations.
- Generics, anonymous functions, `match` as a value, constants and methods.
- Libraries written in Ray: files, HTTP client and server, TCP with TLS, JSON, time, cryptography and more.
- C FFI behind the `ffi` permission (`foreign function ... from "c"`).
- Every compiler error says how to fix it, also as JSON.

The language reference is in [SPEC.md](SPEC.md), the architecture in [docs/architecture.md](docs/architecture.md) and the agent workflow in [docs/agents.md](docs/agents.md).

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

Useful variables: `RAYLINE_CACHE`, `RAYLINE_SANITIZE`, `RAY_LEAKCHECK`, `RAY_CLOCK`,
`RAY_RANDOM_SEED`, `RAY_HTTP_FIXTURES`, `RAY_PARALLEL_LIMIT`, `RAYLINE_JOBS`,
`RAYLINE_NO_CACHE`, `RAYLINE_SHARD_SIZE`, `RAYLINE_SELF_PROFILE`.

`rayline build/run/test` reuse verified artifacts and shard objects; pass
`RAYLINE_NO_CACHE=1` to force a full rebuild, and `--self-profile-json` for
phase timings.
