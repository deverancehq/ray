<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/social/png/readme-header-dark.png">
  <img alt="Ray" src="assets/brand/social/png/readme-header-light.png">
</picture>

<p align="center">
  A compiled language where every function says how it can fail and what it can touch.
</p>

<p align="center">
  <a href="docs/get-started.md">Get started</a> ·
  <a href="docs/guide.md">Guide</a> ·
  <a href="examples/README.md">Examples</a> ·
  <a href="SPEC.md">Reference</a>
</p>

> [!WARNING]
> Ray is in development. The language can change between 0.x versions.

```ts
import console
import files

type Config { name: Text, port: Integer = 8080 }

type ConfigError = Missing(path: Text) | Invalid(reason: Text)

function load(path: Text): Config fails ConfigError uses files {
  content = try files.read(path) or fail Missing(path: path)
  return try content.json<Config>()
    or error => fail Invalid(reason: error.message)
}

function main() uses console, files {
  match load("config.json") {
    config: Config => console.write("{config.name} on port {config.port}")
    Missing(path) => console.write("no file at {path}")
    Invalid(reason) => console.write("bad config: {reason}")
  }
}
```

```console
$ rayline run
api on port 8080
```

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

```bash
rayline new hello && cd hello && rayline run
```

Or paste this into your coding agent:

```text
Set up Ray from https://github.com/deverancehq/ray, then read `rayline guide`.
```

In Claude Code, the `ray` plugin in this repository adds skills for the language
(`ray:syntax`, `ray:testing` and others). From a clone:

```bash
claude --plugin-dir path/to/ray
```

## The compiler explains itself

Forget `uses files` and the build stops with the fix:

```text
error[permission]: missing permission `files`
 --> main.ray:9:17
  |
9 |   content = try files.read(path) or fail Missing(path: path)
  |                 ^^^^^^^^^^^^^^^^ this needs `files`
  = note: a function declares everything it can touch
  = help: add `uses files` to the signature
```

The same report comes as JSON, and `rayline check --fix` applies it.

## Why Ray

- **Read a signature, know the risk.** `fails` lists the errors, `uses` lists the permissions.
- **Dependencies stay in their box.** A package cannot exceed the permissions you allow it.
- **Less to get wrong.** No `null`, exceptions, classes or memory annotations. `match` is exhaustive.
- **Built for agents.** Compact docs with `rayline guide`, JSON from every reporting command.
- **Native binaries.** Compiled through LLVM.

## One tool

| Command | Does |
|---|---|
| `rayline check` | types, errors and permissions |
| `rayline test [path]` | runs the affected tests in `tests/`, which mirrors `source/` |
| `rayline run` | builds and runs |
| `rayline build` | optimised native binary |
| `rayline format` | one style, no options |
| `rayline add` | adds a dependency, by repository or catalog name |
| `rayline search` | finds packages in the catalog |
| `rayline lsp` | language server for your editor |

## Learn more

[Working with agents](docs/agents.md) · [VS Code](editors/vscode/README.md) · [Architecture](docs/architecture.md)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for how to send changes and release, and the
[development notes](docs/development.md) for the build and test internals.

## License

[MIT](LICENSE)
