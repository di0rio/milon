<picture>
  <source media="(prefers-color-scheme: dark)" srcset="design/logo/svg/horizontal-on-dark.svg">
  <img src="design/logo/svg/horizontal-black.svg" alt="milon" width="280">
</picture>

A test runner interface for JavaScript and TypeScript that lives in your editor's terminal.

![milon showing one failing test](design/screenshot.png)

milon uses the Vitest already installed in your project, so your config, plugins and mocks keep working. It needs Vitest 3 or newer and Node.js.

> **Early work.** It is not on npm yet. Coverage is not supported yet: milon turns it off and says so.

## Use it

```sh
cargo install --path crates/cli   # from this repository, needs Rust

milon                 # opens, and runs the affected tests when you save
milon button          # only files whose path contains "button"
milon -t 'adds two'   # only tests whose name matches
```

| Key | What it does |
| --- | --- |
| type | filter by file or test name |
| `↑` `↓` | move |
| `Enter` | read the failure: diff, source and place |
| `Tab` | run that file again |
| `/` | commands: `all`, `failed`, `slow`, `output`, `update`, `stop`, `quit` |
| `Esc` | clear or go back |
| `Ctrl-C` | quit |

`/slow` shows where the time goes: environment, setup, import or the tests themselves.

A test that never ends does not lock milon. `/stop` replaces the engine after 3 seconds and names the file.

## In CI

In CI and in pipes, milon runs once and prints plain text. `milon run` does the same anywhere, and `--json` prints one event per line.

Exit codes: `0` passed, `1` tests failed, `2` could not run, `130` interrupted.

## How it works

| Path | What |
| --- | --- |
| `crates/protocol` | Messages between milon and a test engine. No I/O. |
| `crates/core` | Run state built from events, the engine process, and the Vitest adapter. |
| `crates/tui` | The interface. `app.rs` is the state, `view.rs` draws it, `theme.rs` has every colour. |
| `crates/cli` | The `milon` command and the plain text output. |

The engine is a separate process that speaks a line protocol, so another engine can replace Vitest later without touching the interface.

## Development

```sh
npm ci --prefix fixtures
cargo test
cargo clippy --all-targets -- -D warnings
```

## License

MIT, see [LICENSE](LICENSE).
