# DESIGN.md · milon

> If this file and the code disagree, the code wins until the person decides. Note the conflict under Open questions.

## Product
An open source test runner interface for JavaScript and TypeScript projects. Developers use it in a terminal, next to their editor. It runs the tests of Vitest projects with an engine of its own, and starts the Vitest of the project for what that engine lacks.
Main job of the main screen: see what broke, understand why, and run it again without leaving the keyboard.

## Audience and voice
Frontend developers who know npm and Vitest but not Rust or terminal tools (assumed). It must be easy to use: no manual needed for the first run.
Short, direct, plain words. Interface in English (assumed, like the README). Say what happened and what to do next. No jokes in errors (assumed).

## Mood
Words: modern, clean, strong (strong is assumed, from the logo).
Never like: Anthropic's warm palette, anything purple, clip art, a dashboard full of boxes (the last one is assumed).

## Brand
Logo: bull in a discus. Files and rules in `design/logo/README.md`.
Lime `#C6F432` means a passing test and nothing else. Red `#FF6369` means a failing test. Skipped is grey. Cursor and selection are white.
Font: whatever the terminal uses.

## References
- Claude Code: the reference for interaction, not for looks or purpose.
  - Take: it stays open and interactive; you type at the bottom and results appear above; `/` lists the commands; finished output stays in the terminal history (details assumed).
  - Avoid: looking like a chat. milon has no conversation: the content is a list of results that updates in place (assumed).
- Grok and Cursor: the reference for looks.
  - Take: black and white, sharp shapes, few elements.
  - Avoid: hiding information to look clean (assumed).

## Constraints
- Home is the terminal panel inside Cursor, VS Code and Zed. The panel is short and often narrow, so everything must work in 60 x 12 (size assumed). A terminal of 100 x 30 or more shows the list and the selected result side by side.
- Editors keep many shortcuts for themselves. Use only plain keys: letters, `/`, arrows, Enter, Esc and Tab. Never Ctrl, Alt or function keys, except Ctrl-C.
- Show places as `path:line:column`, relative to the root, so the editor can turn them into a link.
- One command to start, with nothing to configure.
- Works in 256 colours, with `NO_COLOR`, and on light and dark themes (assumed).
- Colour never carries meaning alone: `✓`, `✗` and `-` always go with it.
- Keyboard first. The mouse is optional (assumed).
- No animation except progress (assumed).
- Without a terminal (CI, pipes), milon prints plain text and never opens the interface.

## Decisions log
- 2026-12-22 — Name: milon — free on npm and crates.io when checked; Milo of Croton.
- 2026-12-22 — Logo: discus, in lime and black — modern and clean; purple and the warm palette were rejected.
- 2026-12-22 — Lime only means "passed" — a green run shows the brand without weakening the signal.
- 2026-12-22 — Claude Code is the interaction reference — it is interactive; its purpose is different.
- 2026-12-22 — Brief approved. milon draws inside the normal terminal, and goes full screen only to read a failure.
- 2026-12-22 — It must be easy to run in the terminals of Cursor, Zed and VS Code — that is where people will use it.
- 2026-12-22 — Foundations approved, first version of the interface built.
- 2026-12-22 — `milon` stays open and watches; `milon run`, CI and pipes run once (assumed) — watching is what the reference does.
- 2026-12-22 — The npm package is `milon-cli`, the command stays `milon` — npm refuses `milon` as too similar to milio, jison and sinon.
- 2026-12-22 — One npm package holds the binary of every system — one page, easier to understand; it cost 3.8 MB per download then, 21 MB in 0.2.2, and about 23 MB with the licences of 0.4.0.
- 2026-12-24 — Ctrl-C in the interface exits with 130, `/quit` with 0 — like the watch mode of Vitest and `milon run`.
- 2026-12-29 — From 100 x 30 on, milon fills the terminal, with the result next to the list — for people who use a terminal outside their editor. Only the size decides, so there is no option. This replaces "goes full screen only to read a failure".
- 2026-12-29 — Each system has a package of its own, and `milon-cli` asks for all of them as optional — a download of 5 MB and not 23. This replaces "One npm package holds the binary of every system".
- 2026-12-30 — The large view shows only the essential: names on the left, what broke on the right, the rest behind Enter — it has to be easy at first sight. The keys are the same in both sizes.

## Open questions
- Lime and red also colour the diff of a failure: expected in lime, received in red. "Lime `#C6F432` means a passing test and nothing else" does not allow that. Change the rule or the diff.
- Everything marked "(assumed)" above.
