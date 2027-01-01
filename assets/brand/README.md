# Ray brand kit

SVG files are the masters. PNG and ICO files are generated: run `./build.sh` (ImageMagick 7 with librsvg) after editing an SVG.
Lockups, app icons and social images hold their own copy of the mark and wordmark, so a change to either must be applied to those SVGs too.

## Files

| Path | Contents |
| --- | --- |
| `mark/ray-mark.svg` | Mark, black or white following `prefers-color-scheme` |
| `mark/ray-mark-{black,white}.svg` | Mark; PNG at 512 and 1024 in `mark/png/` |
| `logo/ray-wordmark-{black,white}.svg` | Wordmark |
| `logo/ray-lockup-{horizontal,stacked}-{black,white}.svg` | Mark and wordmark; PNGs in `logo/png/` |
| `icons/app-icon.svg` | Rounded app icon; PNG at 1024, 512, 192 |
| `icons/app-icon-maskable.svg` | Maskable icon, 512 |
| `icons/apple-touch-icon.svg` | Opaque touch icon, 180 |
| `favicon/favicon.svg` | Favicon, follows `prefers-color-scheme` |
| `favicon/favicon.ico` | 16, 32, 48; built from `favicon/favicon-tile.svg` |
| `social/github-social-preview.svg` | 1280x640 |
| `social/open-graph.svg` | 1200x630 |
| `social/readme-header-{light,dark}.svg` | 1280x320 |
| `colors.json` | Color tokens |

PNG versions of the social images are in `social/png/`.

## Colors

| Token | Hex | RGB |
| --- | --- | --- |
| black | `#000000` | 0, 0, 0 |
| white | `#FFFFFF` | 255, 255, 255 |

## Typography

The wordmark is Montserrat Bold, converted to outlines. Montserrat is copyright the Montserrat Project Authors (https://github.com/JulietaUla/Montserrat) and licensed under the SIL Open Font License 1.1. The SVG files do not need the font installed.

## Clear space

Keep an empty margin of at least one quarter of the mark's height on every side of the mark or lockup. The lockup SVGs and PNGs are cropped tight and include no margin.

## Minimum size

| Asset | Minimum width |
| --- | --- |
| Mark | 16 px |
| Wordmark | 48 px |
| Horizontal lockup | 96 px |
| Stacked lockup | 48 px |

## Do

- Use black on light backgrounds and white on dark backgrounds.
- Use the flat mark without a background. Where an opaque tile is required, use a white mark on `#000000`.
- Scale proportionally.

## Don't

- Recolor, add gradients, shadows or outlines.
- Rotate, skew, stretch or mirror.
- Change the spacing between the beams, or between the mark and the wordmark.
- Retype the wordmark in a font.
- Place the mark on a busy or low-contrast background.
