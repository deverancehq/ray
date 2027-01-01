#!/bin/sh
# Builds and runs a program with a bundled toolchain and nothing else on PATH.
# Usage: sh scripts/test-bundle.sh DIR   (DIR holds `rayline` and `toolchain/`)
set -eu

bundle=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# An empty PATH and no override, so nothing but the bundle can compile.
run() {
    env -u RAYLINE_CLANG -u RAYLINE_SANITIZE PATH="$work/empty" RAYLINE_CACHE="$work/cache" "$bundle/rayline" "$@"
}

cd "$work"
run new hello
cd hello
run run
run build
run test
