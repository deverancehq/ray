#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
output="${TMPDIR:-/tmp}/ray-runtime-test"

if ! command -v clang >/dev/null 2>&1; then
  echo "clang is required to build the Ray runtime" >&2
  exit 1
fi

clang -std=c11 -Wall -Wextra -Werror -O2 \
  -I"$root/packages/runtime/include" \
  "$root/packages/runtime/tests/runtime_test.c" \
  "$root/packages/runtime/source/ray_runtime.c" \
  -o "$output"

"$output"
