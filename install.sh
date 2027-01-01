#!/bin/sh
# Installs the latest release of rayline.
#   RAYLINE_VERSION      a tag such as v0.1.0, instead of the latest
#   RAYLINE_INSTALL_DIR  where to put the binary (default ~/.local/bin)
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
  archive=rayline-x86_64-linux.tar.gz
  directory=${RAYLINE_INSTALL_DIR:-$HOME/.local/bin}

  temporary=$(mktemp -d)
  trap 'rm -rf "$temporary"' EXIT
  curl -fsSL "$url/$archive" -o "$temporary/$archive" || fail "cannot download $url/$archive"
  curl -fsSL "$url/$archive.sha256" -o "$temporary/$archive.sha256" || fail "cannot download the checksum"
  (cd "$temporary" && sha256sum -c "$archive.sha256" >/dev/null) || fail "the checksum does not match"

  tar -xzf "$temporary/$archive" -C "$temporary" rayline
  mkdir -p "$directory"
  install -m 755 "$temporary/rayline" "$directory/rayline"
  echo "installed $("$directory/rayline" version) in $directory"

  command -v clang >/dev/null || echo "warning: rayline needs clang to build programs"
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

fail() {
  echo "error: $1" >&2
  exit 1
}

# Called last, so a download cut short runs nothing.
main
