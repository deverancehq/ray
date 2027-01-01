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

Nothing is tagged by hand. Use [Conventional Commits](https://www.conventionalcommits.org):

1. Work on a branch and open a pull request against `develop`.
2. Open a pull request from `develop` to `main` and merge it.
3. The Release workflow opens a pull request with the next version and the
   changelog. Merge it to publish the tag, the binary, its checksum, the VS Code
   extension and the notes.
4. Merge `main` back into `develop`.
