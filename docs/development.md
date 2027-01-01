# Development

```bash
cargo test
```

The programs in `tests/programs` are compiled and run with AddressSanitizer and a leak detector; those in `tests/rejected` must fail with the code on their first line.

Useful variables: `RAYLINE_CACHE`, `RAYLINE_SANITIZE`, `RAY_LEAKCHECK`,
`RAY_PARALLEL_LIMIT`, `RAYLINE_JOBS`, `RAYLINE_NO_CACHE`, `RAYLINE_SHARD_SIZE`,
`RAYLINE_SELF_PROFILE`.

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

## Release

1. Set the version in `Cargo.toml` and `editors/vscode/package.json`.
2. Update the changelog with [git-cliff](https://git-cliff.org):
   `git cliff --tag vX.Y.Z -o CHANGELOG.md`, and commit it.
3. Push the tag `vX.Y.Z`. The Release workflow runs the checks and publishes the
   binary, its checksum, the VS Code extension and the notes.
