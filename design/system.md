# milon design system

The look and behaviour of the terminal interface. The code is `crates/tui/src/theme.rs`. See it in your own terminal:

```sh
cargo run -p milon-tui --example foundations          # dark theme
cargo run -p milon-tui --example foundations light    # light theme
```

**Status:** foundations approved on 2026-12-22. The components live in `crates/tui/src/view.rs`.

## Colour roles

| Role | Dark | Light | 256 colours | Use |
| --- | --- | --- | --- | --- |
| `text` | terminal | terminal | terminal | Everything by default |
| `heading` | terminal, bold | terminal, bold | same | One per view |
| `muted` | `#9A9A9A` | `#666666` | 247 / 241 | Durations, counts, hints, skipped |
| `line` | `#4A4A4A` | `#C8C8C8` | 239 / 251 | Rules. Never information |
| `passed` | `#C6F432` | `#4F6B00` | 191 / 58 | A passing test only |
| `failed` | `#FF6369` | `#C4262E` | 203 / 160 | A failing test only |

milon never paints a background, so it fits any editor theme. `muted`, `passed` and `failed` have at least 4.5:1 contrast; a test checks it. With `NO_COLOR`, marks and bold do all the work.

## Marks

`✓` passed, `✗` failed, `-` skipped, `~` passed after a retry, `·` queued, `◐` running, `▌` selected, `›` input. Each one is one column wide.

## Space

- Every row starts with a 2 column gutter: the selection bar, then a space.
- 2 columns between columns, 1 empty line between groups.
- Content is at most 100 columns wide. Under 60 columns, rows drop the duration.
- The live area is at most 12 rows and shrinks with the panel, so earlier output stays in sight.
- From 100 x 30 on, the view fills the terminal: 1 empty cell around it, the list on the left (two fifths, up to 56 columns) and the selected result on the right (up to 100).
- There, each thing shows once. The list has only marks and names. The result has only what broke, or every test when nothing did. Enter shows the rest: where the time went, the tests that passed and unused snapshots.
- No boxes. One line above the input is the only border, and in the large view one more between the list and the result.

## Interaction

| State | How it looks |
| --- | --- |
| Selected | A bar in the gutter. No background, no bold, no colour change |
| Focus | The input always has it. Arrows move the selection at the same time |
| Running | The mark changes. The row keeps its width |
| Disabled | `muted`, with the reason next to it |
| Reading | Enter opens the whole result. Esc goes back to the same row |
| Large view | The result follows the selection. A line under the header shows how many files failed and passed |

There is no hover or pressed state: the mouse is not needed.

Keys: typing filters, arrows move, Enter opens, Tab reruns the file, `/` lists the commands, Esc goes back, Ctrl-C quits. Nothing else is required to use milon.

## Motion

The running mark changes every 120 ms. The screen is drawn at most 30 times per second, and only when something changed. Nothing else moves.

## How we write

- English, sentence case, no exclamation marks.
- Say what happened, then what to do: `No test matches. Press Esc to clear.`
- Numbers first: `2 failed`, not `Failed: 2`.
- Places are always `path:line:column`, relative to the project.

## Order and wording of results

- What broke comes first, then what runs, what waits, and what is fine.
- The selection stays on its row when the order changes.
- The header counts everything that is broken now, including files from earlier runs. It never says "All passed" while one of them still fails.
- The last outcome moves to the terminal history when a new run replaces it. The large view leaves only the last one, when milon ends.
