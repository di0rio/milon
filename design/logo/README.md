# milon logo

![The identity in use](png/board.png)

**The idea.** A bull stands in a discus, and its horns, legs and head form an M. Milo of Croton is said to have carried a calf every day until it was a bull, and to have stood on an oiled discus that nobody could push him off.

## Which file

| Where | File |
| --- | --- |
| README, site header, dark ground | `svg/horizontal-on-dark.svg` |
| README, site header, light ground | `svg/horizontal-black.svg` |
| Narrow or square space | `svg/stacked-*.svg` |
| Avatar, app icon | `web/icon-512.png` |
| Browser tab | `web/favicon.svg`, `web/favicon.ico` |
| GitHub social preview | `png/social.png` |
| 24 px or less | `svg/symbol-small-*.svg` |

## Colour

| Name | Value | Use |
| --- | --- | --- |
| Lime | `#C6F432` | The mark on dark, and a passing test. 256-colour terminals: `191`. |
| Black | `#0A0A0A` | Grounds, and the mark on light. |
| White | `#FAFAFA` | Text, cursor and selection on dark. |
| Red | `#FF6369` | A failing test. Never part of the logo. |
| Olive | `#4F6B00` | Green text on light grounds. |

The name comes from the olive crown of an Olympic winner. In the terminal, lime only ever means "passed", and a symbol always goes with the colour.

## Rules

- Keep free space of one bull leg (15% of the symbol height) on every side.
- Smallest sizes: symbol 16 px, horizontal 24 px high.
- Lime on white has a contrast of 1.2:1. On light grounds use the black mark or the app icon.
- Do not rotate, outline, add effects, or fill the bull. It is always the ground showing through.

## Change it

`build.py` holds every shape and colour. Do not edit `svg/`, `png/` or `web/` by hand.

```sh
npm ci
npm run render
```
