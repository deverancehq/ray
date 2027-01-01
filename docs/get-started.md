# Get started

Ray runs on Linux x86-64.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/deverancehq/ray/main/install.sh | sh
```

You also need `clang`. `http` uses libcurl, `crypto` and TLS use OpenSSL, and
dependencies need `git`.

## A first project

```bash
rayline new hello
cd hello
rayline run
```

`source/main.ray` is the program and `source/main.test.ray` its tests.

## The loop

```bash
rayline check          # types, errors and permissions
rayline test           # the tests your change affects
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
