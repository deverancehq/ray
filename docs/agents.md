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

`check`, `audit`, `test`, `bench`, `profile`, `build` and `run` accept `--json` and always print
one JSON object with `ok` and `diagnostics`; failures still parse as JSON and
use a non-zero exit status.

```json
{ "ok": true, "diagnostics": [] }
{ "ok": false, "diagnostics": [ { "code": "type", "file": "main.ray", "line": 4, "column": 3 } ] }
{ "ok": true, "diagnostics": [], "output": "build/release/app" }
{ "ok": true, "diagnostics": [], "tests": [ { "name": "adds", "status": "cached", "message": "" } ] }
{ "ok": true, "diagnostics": [], "exitCode": 0, "stdout": "hi\n", "stderr": "" }
```

`test --json` includes one entry per considered `test` block with `status`
(`passed`, `failed` or `cached`) and `message`, in module/item order; `--only`
restricts the entries to the requested tests. It also reports `executed` and
`cached` counts. `build --json` includes the binary path in `output`; `run
--json` captures `exitCode`, `stdout` and `stderr`; `audit --json` adds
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
rayline bench --json
rayline profile --json
rayline test --coverage --json
rayline build --explain-cost
rayline build --explain-cost source/main.ray
rayline run --cost
```

`bench` times the `benchmark "name" { ... }` blocks, optimised; `profile` says
which Ray functions and lines take the CPU time (Linux `perf`); `test
--coverage` lists the lines no test runs.

`build --explain-cost` prints a static copy plan: each read that retains a heap
value instead of moving it, with its location, function, type and reason.
`run --cost` instruments the build and prints the actual number of reference
copies to standard error after the program finishes.

`--self-profile-json` (or `RAYLINE_SELF_PROFILE=1`) prints one JSON line to
standard error with phase timings (`load`, `check`, `codegen`, `runtime`,
`object_compile`, `clang`, artifact hits) and metrics.

Verified artifacts are reused for `build`, `run` and `test`; changed functions
recompile per shard through a content-addressed object cache. `RAYLINE_JOBS`
bounds workers, `RAYLINE_SHARD_SIZE` sets the functions per shard (default 64),
and `RAYLINE_NO_CACHE=1` bypasses every cache. Sources are fingerprinted with a
stat cache before parsing, full and stripped AST caches load in parallel, module
interfaces are hashed once and reused, and a per-recipe build manifest reuses
untouched shards after body-only edits (falling back to a full build when
structure, generics, defaults or calls change). `benchmarks/rebuild.py` measures
cold, no-op, edit, revert and test rebuild times.

`rayline test` also caches pure test verdicts in `build/test-cache`.
Selection uses each test's transitive import cone: editing a module reruns its
own tests and the tests of modules that import it, while unrelated pure tests
stay cached. A test is pure when it declares no `uses`, no `with` and its AST has no
`parallel`; impure tests always run. Keys include the compiler build, test
recipe, test name/ordinal, module identity and cone content hash. Only passes
are stored, old verdicts are preserved so reverting is a hit, failures are never
stored, and a failed/aborted compile leaves the cache untouched. `--only <name>`
is repeatable and always executes the requested tests through the runtime
`RAY_TEST_FILTER_FILE` filter; `--all`/`--all-reaching` execute all tests and
refresh passes; `--no-cache` disables verdict reads, writes and selection. When
every test is cached no binary is compiled or executed, and human output marks
cached tests and adds the cached count to the summary.

## 4. Learn and look before writing

```bash
rayline guide              # the topics; `rayline guide testing` prints one
rayline show load --callers
```

Tests replace the world in their header (`with http.fake(...)`,
`time.fixed(...)`, `random.seeded(...)`, `environment.fake(...)`,
`files.temporary(...)`); see SPEC.md. Environment variables cannot fake
anything in a built program. `RAY_PARALLEL_LIMIT` bounds the workers of
`parallel` and `parallelMap` (32 by default).

## 5. C FFI

A `foreign function` declares a C symbol and its library. Callers must declare
`uses ffi`, which is visible in signatures and can be restricted in a
dependency's `allow` list.

```ray
foreign function strlen(text: Text): Integer from "c"
foreign function strerror(code: Integer): Text from "c" as "strerror"
```

`Integer` is `int64_t`, `Float` is `double`, `Boolean` is `int64_t` and `Text`
is `const char *`. Other sizes, structs, unions, pointers, callbacks, `Bytes`
and `List` cross too: see "C types" in `SPEC.md` and `rayline explain ffi`. FFI bypasses Ray's memory safety: keep it behind small typed wrappers
and review any foreign library you load.

## 6. Concurrency and permissions

`parallel` and `parallelMap` run up to `RAY_PARALLEL_LIMIT` workers at once.
The first failure cancels the others cooperatively: network, files, processes
and `clock.sleep` notice cancellation, and loops stop at their next iteration.
Network, HTTP, TLS, PostgreSQL and WebSocket operations have explicit timeouts.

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
