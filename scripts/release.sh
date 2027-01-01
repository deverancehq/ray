#!/bin/sh
# Writes the next version and its changelog, and commits them. Run on a branch
# off `develop` (or on `develop`); merging that into `main` publishes it.
# Usage: sh scripts/release.sh
set -eu
cd "$(git rev-parse --show-toplevel)"

[ -z "$(git status --porcelain)" ] || { echo "commit or stash your changes first" >&2; exit 1; }
git fetch --quiet --tags origin

current="v$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)"
if ! git log --format=%s "$current..HEAD" | grep -qE '^(feat|fix|perf)(\(.*\))?!?:|^[a-z]+(\(.*\))?!:'; then
    echo "nothing to release since $current"
    exit 0
fi
tag=$(git cliff --bumped-version)
version=${tag#v}

sed -i "s/^version = \".*\"$/version = \"$version\"/" Cargo.toml
cargo update --workspace
# Only the version lines: `npm version` would reformat the whole file.
sed -i "0,/\"version\": \".*\"/s//\"version\": \"$version\"/" editors/vscode/package.json
sed -i "1,12s/\"version\": \".*\"/\"version\": \"$version\"/" editors/vscode/package-lock.json
git cliff --tag "$tag" -o CHANGELOG.md

git commit -am "chore(release): $tag"
