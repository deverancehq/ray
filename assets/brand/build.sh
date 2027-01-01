#!/bin/sh
# Regenerates every PNG and ICO from the SVG masters. Needs ImageMagick 7 with librsvg.
set -eu
cd "$(dirname "$0")"

# render SVG WIDTH OUT [extra magick args]: rasterise at the target width
render() {
  src=$1 width=$2 out=$3
  shift 3
  native=$(sed -n '1s/.* width="\([0-9.]*\)".*/\1/p' "$src")
  density=$(awk "BEGIN { print 96 * $width / $native }")
  magick -background none -density "$density" "rsvg:$src" -resize "${width}x" "$@" \
    -strip -define png:exclude-chunks=date,time "$out"
}
alpha() { render "$1" "$2" "PNG32:$3"; }
opaque() { render "$1" "$2" "PNG24:$3" -background '#000000' -alpha remove -alpha off; }

rm -rf mark/png logo/png icons/png social/png favicon/favicon.ico
mkdir -p mark/png logo/png icons/png social/png

for c in black white; do
  for s in 512 1024; do alpha mark/ray-mark-$c.svg $s mark/png/ray-mark-$c-$s.png; done
  alpha logo/ray-wordmark-$c.svg 1024 logo/png/ray-wordmark-$c.png
  alpha logo/ray-lockup-horizontal-$c.svg 2048 logo/png/ray-lockup-horizontal-$c.png
  alpha logo/ray-lockup-stacked-$c.svg 1024 logo/png/ray-lockup-stacked-$c.png
done

for s in 1024 512 192; do alpha icons/app-icon.svg $s icons/png/app-icon-$s.png; done
opaque icons/app-icon-maskable.svg 512 icons/png/app-icon-maskable-512.png
opaque icons/apple-touch-icon.svg 180 icons/png/apple-touch-icon.png

for f in social/*.svg; do
  name=$(basename "$f" .svg)
  width=$(sed -n '1s/.* width="\([0-9]*\)".*/\1/p' "$f")
  opaque "$f" "$width" "social/png/$name.png"
done

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for s in 16 32 48; do alpha favicon/favicon-tile.svg $s "$tmp/$s.png"; done
magick "$tmp/16.png" "$tmp/32.png" "$tmp/48.png" favicon/favicon.ico
