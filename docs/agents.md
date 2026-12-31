# Agent workflow

Ray is designed to be changed safely by an agent without reading whole files.
`rayline` keeps the feedback loop small and machine-readable.

## 1. Inspect before editing

```bash
rayline audit --json
rayline check --json
```

- `audit` lists every function's declared and required permissions, targets
  that are only known at run time (paths, hosts, programs coming from variables),
  and differences between a dependency's `allow` list and what it declares.
- `check --json` reports diagnostics with the file, line, column, code, notes,
  help text and safe fixes.
- `rayline doc <name>` prints public signatures and `///` documentation.

### JSON contract

`check`, `audit`, `test`, `build` and `run` accept `--json` and always print
one JSON object with `ok` and `diagnostics`; failures still parse as JSON and
use a non-zero exit status.

```json
{ "ok": true, "diagnostics": [] }
{ "ok": false, "diagnostics": [ { "code": "type", "file": "main.ray", "line": 4, "column": 3 } ] }
{ "ok": true, "diagnostics": [], "output": "target/ray/release/app" }
{ "ok": true, "diagnostics": [], "tests": [ { "name": "adds", "status": "passed", "message": "" } ] }
{ "ok": true, "diagnostics": [], "exitCode": 0, "stdout": "hi\n", "stderr": "" }
```

`test --json` includes one entry per `test` block with `status` (`passed` or
`failed`) and `message`; `build --json` includes the binary path in `output`;
`run --json` captures `exitCode`, `stdout` and `stderr`; `audit --json` adds
`packages`, `functions` and `dynamic`.

## 2. Make a focused edit

Run `rayline lsp` for completion, hover, go-to-definition, diagnostics,
quick fixes, rename and refactoring in any editor. The VS Code extension starts
it automatically.

`check --fix` applies only changes that are certainly right. `check --strict`
adds warnings for unused parameters and `_`-named locals without changing the
exit status for warnings; combine it with `--json` in CI.

## 3. Measure before optimising

```bash
rayline build --explain-cost
rayline build --explain-cost source/main.ray
rayline run --cost
```

`build --explain-cost` prints a static copy plan: each read that retains a heap
value instead of moving it, with its location, function, type and reason.
`run --cost` instruments the build and prints the actual number of reference
copies to standard error after the program finishes.

`--self-profile-json` (or `RAYLINE_SELF_PROFILE=1`) prints one JSON line to
standard error with phase timings (`load`, `check`, `codegen`, `runtime`,
`object_compile`, `clang`, artifact hits) and metrics.

Verified artifacts are reused for `build`, `run` and `test`; changed functions
recompile per shard through a content-addressed object cache. `RAYLINE_JOBS`
bounds workers, `RAYLINE_SHARD_SIZE` sets the functions per shard (default 256),
and `RAYLINE_NO_CACHE=1` bypasses every cache. `benchmarks/rebuild.py` measures
cold, no-op, edit, revert and test rebuild times.

## 4. Run with fixtures

External effects can be made deterministic with environment variables:

| Variable | Meaning |
|---|---|
| `RAY_CLOCK` | Fixed `time.now()` in milliseconds since the Unix epoch |
| `RAY_RANDOM_SEED` | Seed for a deterministic `random.integer` / `random.float` stream |
| `RAY_HTTP_FIXTURES` | File of tab-separated `METHOD URL STATUS BODY` lines; `*` matches any method or URL |
| `RAY_PARALLEL_LIMIT` | Maximum concurrent workers for `parallel` and `parallelMap` (default 32) |

HTTP fixture example:

```text
GET	https://api.example.com/users/1	200	{"name":"Ada"}
POST	*	503	unavailable
```

When `RAY_HTTP_FIXTURES` is set, requests never touch the network. A request
without a matching line fails with a normal `http.Error`.

## 5. C FFI

A `foreign function` declares a C symbol and its library. Callers must declare
`uses ffi`, which is visible in signatures and can be restricted in a
dependency's `allow` list.

```ray
foreign function strlen(text: Text): Integer from "c"
foreign function strerror(code: Integer): Text from "c" as "strerror"
```

Parameters are `Integer` (`int64_t`), `Float` (`double`), `Boolean` (`int64_t`)
and `Text` (`const char *`); results may also be `Unit` or `Text?` (`NULL` is
`none`). FFI bypasses Ray's memory safety: keep it behind small typed wrappers
and review any foreign library you load.

## 6. Concurrency and permissions

`parallel` and `parallelMap` run up to `RAY_PARALLEL_LIMIT` workers at once.
The first failure cancels the others cooperatively: network, files, processes
and `clock.sleep` notice cancellation; pure loops do not. Network, HTTP, TLS,
PostgreSQL and WebSocket operations have explicit timeouts.

Scoped permissions such as `uses files("data")` are enforced both statically
and at run time. A dynamic target that falls outside the allowed paths,
programs or hosts is reported as a typed diagnostic:

```text
error[permission]: no permission to use the file `secret.txt`
 --> main.ray:12
```

## 7. Verify

```bash
rayline format --check
rayline check --strict --json
rayline test
git diff --check
```

The bundled example in [examples/agent](../examples/agent) is a small project
you can run through the same loop.
