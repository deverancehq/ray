#!/bin/sh
# Installs the latest release of rayline.
#   RAYLINE_VERSION      a tag such as v0.1.0, instead of the latest
#   RAYLINE_INSTALL_DIR  where to put the binary (default ~/.local/bin)
#   RAYLINE_BUNDLE       1 to include clang and lld, 0 not to (default: 1 without clang)
#   RAYLINE_BASE_URL     where to download from, for testing
set -eu

main() {
  [ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] ||
    fail "only Linux x86-64 has a release; build from source with cargo"

  releases=https://github.com/deverancehq/ray/releases
  if [ -n "${RAYLINE_VERSION:-}" ]; then
    url="$releases/download/$RAYLINE_VERSION"
  else
    url="$releases/latest/download"
  fi
  url=${RAYLINE_BASE_URL:-$url}
  small=rayline-x86_64-linux.tar.gz
  bundled=rayline-x86_64-linux-clang.tar.xz
  directory=${RAYLINE_INSTALL_DIR:-$HOME/.local/bin}

  temporary=$(mktemp -d)
  trap 'rm -rf "$temporary"' EXIT

  bundle=${RAYLINE_BUNDLE:-}
  if [ -z "$bundle" ]; then
    command -v clang >/dev/null && bundle=0 || bundle=1
  fi
  archive=$small
  if [ "$bundle" = 1 ]; then
    if download "$bundled"; then
      archive=$bundled
    else
      # Releases before the bundle existed have only the small archive.
      [ -z "${RAYLINE_BUNDLE:-}" ] || fail "cannot download $url/$bundled"
      bundle=0
    fi
  fi
  [ "$bundle" = 1 ] || download "$small" || fail "cannot download $url/$small"
  download "$archive.sha256" || fail "cannot download the checksum"
  (cd "$temporary" && sha256sum -c "$archive.sha256" >/dev/null) || fail "the checksum does not match"

  mkdir -p "$directory"
  if [ "$bundle" = 1 ]; then
    # rayline looks for toolchain/ beside itself, so both live outside the PATH.
    library=$directory/../lib/rayline
    mkdir -p "$temporary/bundle" "$library"
    tar -xJf "$temporary/$archive" -C "$temporary/bundle"
    rm -rf "$library/toolchain"
    mv "$temporary/bundle/toolchain" "$library/toolchain"
    install -m 755 "$temporary/bundle/rayline" "$library/rayline"
    ln -sfn ../lib/rayline/rayline "$directory/rayline"
  else
    tar -xzf "$temporary/$archive" -C "$temporary" rayline
    install -m 755 "$temporary/rayline" "$directory/rayline"
  fi
  echo "installed $("$directory/rayline" version) in $directory"

  if [ "$bundle" = 1 ]; then
    [ -f /usr/include/stdio.h ] ||
      echo "warning: building programs needs the C library's development files (libc6-dev or glibc-devel)"
  else
    command -v clang >/dev/null || echo "warning: rayline needs clang to build programs"
  fi
  libraries=$(PATH="$PATH:/sbin:/usr/sbin" ldconfig -p 2>/dev/null || true)
  for library in libcurl.so.4 libssl.so.3 libcrypto.so.3 libsqlite3.so.0 libpcre2-8.so.0; do
    case $libraries in
      "" | *"$library"*) ;;
      *) echo "note: $library is missing; only programs that use it need it" ;;
    esac
  done
  case ":$PATH:" in
    *":$directory:"*) ;;
    *) echo "warning: add $directory to your PATH" ;;
  esac
}

download() {
  curl -fsSL "$url/$1" -o "$temporary/$1"
}

fail() {
  echo "error: $1" >&2
  exit 1
}

# Called last, so a download cut short runs nothing.
main
