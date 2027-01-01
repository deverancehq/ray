# Contributing

## Changes

1. Branch off `develop`.
2. Run `cargo test`.
3. Commit with [Conventional Commits](https://www.conventionalcommits.org). The
   changelog and the next version come from them.
4. Open a pull request against `develop`.

Build variables and test caching are in the [development notes](docs/development.md).

## Releasing

Nothing is tagged by hand. You need [git-cliff](https://git-cliff.org).

1. On a branch off `develop`, write the next version and its changelog:

   ```bash
   sh scripts/release.sh
   ```

2. Get that commit into `develop` through a pull request.
3. Open a pull request from `develop` to `main` and merge it. The Release
   workflow publishes the tag, the binary (alone, and with clang and
   lld) and their checksums, the VS Code
   extension and the notes.
4. Merge `main` back into `develop`.
