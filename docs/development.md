# Development

```bash
cargo test
```

The programs in `tests/programs` are compiled and run with AddressSanitizer and a leak detector; those in `tests/rejected` must fail with the code on their first line.

Useful variables: `RAYLINE_CACHE`, `RAYLINE_SANITIZE`, `RAY_LEAKCHECK`,
`RAY_PARALLEL_LIMIT`, `RAYLINE_JOBS`, `RAYLINE_NO_CACHE`, `RAYLINE_SHARD_SIZE`,
`RAYLINE_SELF_PROFILE`, `RAYLINE_CLANG`.

## Toolchain

`rayline` runs `RAYLINE_CLANG` if set, else `toolchain/bin/clang` beside its
executable, else `clang` from `PATH`. The bundled one has no sanitizer runtimes,
so with `RAYLINE_SANITIZE` it is skipped and a system `clang` is required.

The release packages it from the official LLVM build, pinned in
`.github/workflows/release.yml`. To try the packaging with your own LLVM (`lld`
and compiler-rt installed):

```bash
cargo build --release
sh scripts/bundle-toolchain.sh /tmp/bundle/toolchain clang ld.lld
cp target/release/rayline /tmp/bundle/
sh scripts/test-bundle.sh /tmp/bundle
```

The bundle still uses the system's glibc, `libstdc++` and C development files.

`rayline build/run/test` reuse verified artifacts and shard objects; pass
`RAYLINE_NO_CACHE=1` to force a full rebuild, and `--self-profile-json` for
phase timings. Projects also keep source fingerprints, full and stripped AST
caches, module interface hashes and per-recipe build manifests under
`build/`: unchanged commands avoid parsing, `check` loads stripped ASTs
for unchanged modules, and body-only edits reuse the previous shard layout and
recompile only the affected shards. Release builds use per-shard native objects
for fast relinks.

`rayline test` selects affected tests automatically. A pure test (no `uses`, no `with` and
no `parallel`) is cached by the source of its module and every module reachable
through imports. Only passing verdicts are stored, and older verdicts are kept
so reverting an edit reuses them. Tests with permissions, `parallel`, new
sources or failures always run. Repeatable `--only <name>` runs the named tests
without cache hits (and combines with the runtime filter), `--all` and
`--all-reaching` run every test, and `--no-cache` (or `RAYLINE_NO_CACHE=1`)
disables verdict reads, writes and selection. `test --json` reports `cached`
alongside `passed` and `failed`.
