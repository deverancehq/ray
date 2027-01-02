# Get started

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/deverancehq/ray/main/install.sh | sh
```

Ray runs on Linux x86-64. Building programs needs the C library's development
files (`libc6-dev` on Debian and Ubuntu, `glibc-devel` on Fedora). The installer
brings its own `clang` and `lld` when `clang` is not installed; `RAYLINE_BUNDLE=1`
or `0` decides it instead. The rest are loaded
only by the programs that use them:

| Needs | For |
|---|---|
| libcurl (`libcurl.so.4`) | `http` requests |
| OpenSSL 3 (`libssl.so.3`, `libcrypto.so.3`) | `crypto`, TLS, WebSockets, `postgres` |
| SQLite (`libsqlite3.so.0`) | `sqlite` |
| PCRE2 (`libpcre2-8.so.0`) | `regex` |
| `git` | adding dependencies |

## A first project

```bash
rayline new hello
cd hello
rayline run
```

`source/main.ray` is the program and `tests/main.test.ray` its tests. `tests/`
mirrors `source/`, and tests are written only there.

## The loop

```bash
rayline check          # types, errors and permissions
rayline test           # the tests your change affects
rayline test source    # or a module or folder: its mirror in tests/
rayline format         # one style, no options
rayline build          # optimised binary
```

When an error is not clear, `rayline explain <code>` gives the rule behind it.

## Editor

Install the VS Code extension from the `.vsix` of a release:

```bash
code --install-extension ray-*.vsix
```

Any other editor can run `rayline lsp`.

## Next

- `rayline guide` or [the guide](guide.md): the language, one short card at a time.
- [Examples](../examples/README.md)
- [Language reference](../SPEC.md)
