#!/bin/sh
# Copies what rayline needs of an LLVM installation into DIR, which rayline
# looks for as `toolchain/` beside its executable.
# Usage: sh scripts/bundle-toolchain.sh DIR CLANG LLD
set -eu

[ $# = 3 ] || { echo "usage: sh scripts/bundle-toolchain.sh DIR CLANG LLD" >&2; exit 1; }
out=$1
clang=$(command -v "$2")
lld=$(command -v "$3")
scripts=$(cd "$(dirname "$0")" && pwd)

resource=$("$clang" -print-resource-dir)
resource=$(cd "$resource" && pwd)
builtins=$("$clang" --rtlib=compiler-rt -print-libgcc-file-name)
[ -f "$builtins" ] || { echo "error: compiler-rt builtins not found: $builtins" >&2; exit 1; }
runtime=$(cd "$(dirname "$builtins")" && pwd)

rm -rf "$out"
target="$out/lib/clang/$(basename "$resource")"
relative=${runtime#"$resource"/}
[ "$relative" != "$runtime" ] || relative=lib/linux
mkdir -p "$out/bin" "$target/$relative" "$out/licenses"

cp -L "$clang" "$out/bin/clang"
cp -L "$lld" "$out/bin/ld.lld"
cp -RL "$resource/include" "$target/include"
cp "$builtins" "$target/$relative/"
# Without these clang would take GCC's start files. Named with or without the
# architecture, depending on how LLVM was built.
for name in crtbegin crtend; do
    found=
    for file in "$runtime/clang_rt.$name.o" "$runtime/clang_rt.$name-x86_64.o"; do
        [ ! -f "$file" ] || { cp "$file" "$target/$relative/"; found=1; }
    done
    [ -n "$found" ] || { echo "error: compiler-rt $name not found in $runtime" >&2; exit 1; }
done

# Shared libraries that a system without LLVM may not have. glibc, libstdc++ and
# libgcc_s stay the system's.
# Asked of the originals, which find their libraries where they were installed.
for binary in "$(readlink -f "$clang")" "$(readlink -f "$lld")"; do
    dependencies=$(ldd "$binary")
    case $dependencies in
        *"not found"*) echo "error: unresolved libraries of $binary:" >&2; echo "$dependencies" >&2; exit 1 ;;
    esac
    echo "$dependencies" | awk '$2 == "=>" { print $1, $3 }' | while read -r name path; do
        case $name in
            libc.so.* | libm.so.* | libdl.so.* | libpthread.so.* | librt.so.* | libstdc++.so.* | libgcc_s.so.*) continue ;;
        esac
        mkdir -p "$out/lib"
        cp -L "$path" "$out/lib/$name"
        # Their licences, where the distribution records them (Debian, Ubuntu).
        if command -v dpkg >/dev/null; then
            package=$(dpkg -S "$(basename "$(readlink -f "$path")")" 2>/dev/null | head -n 1 | cut -d: -f1)
            [ -z "$package" ] || cp "/usr/share/doc/$package/copyright" "$out/licenses/$package" 2>/dev/null || true
        fi
    done
done

cp "$scripts/llvm-LICENSE.TXT" "$out/licenses/LLVM-LICENSE.TXT"
cp "$scripts/compiler-rt-LICENSE.TXT" "$out/licenses/compiler-rt-LICENSE.TXT"
if command -v strip >/dev/null; then
    strip "$out/bin/clang" "$out/bin/ld.lld"
fi
du -sh "$out"
