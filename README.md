<picture>
  <source media="(prefers-color-scheme: dark)" srcset="design/logo/svg/horizontal-on-dark.svg">
  <img src="design/logo/svg/horizontal-black.svg" alt="milon" width="280">
</picture>

A test runner interface for JavaScript and TypeScript that lives in your editor's terminal.

![milon showing one failing test](design/screenshot.png)

milon uses the Vitest already installed in your project, so your config, plugins and mocks keep working. It needs Vitest 3 or newer and Node.js.

> **Early work.** Coverage is not supported yet: milon turns it off and says so.

## Install

Try it in a project that uses Vitest, with nothing to install:

| | |
| --- | --- |
| npm | `npx milon-cli` |
| pnpm | `pnpm dlx milon-cli` |
| Bun | `bunx milon-cli` |

Add it to the project:

| | |
| --- | --- |
| npm | `npm install -D milon-cli` |
| pnpm | `pnpm add -D milon-cli` |
| Bun | `bun add -d milon-cli` |

The package is `milon-cli` and the command is `milon`. Use it as your test script. It opens in your terminal and runs once in CI:

```json
{
  "scripts": {
    "test": "milon"
  }
}
```

Or install it for every project:

| | |
| --- | --- |
| npm | `npm install -g milon-cli` |
| pnpm | `pnpm add -g milon-cli` |
| Bun | `bun add -g milon-cli` |

It works on Linux (x64, ARM), macOS (Apple silicon, Intel) and Windows (x64). The right binary is already in the package, so you do not need Rust. Node.js must be installed, also when you use Bun, because Vitest runs in it.

## Use it

```sh
milon                 # opens, and runs the affected tests when you save
milon button          # only files whose path contains "button"
milon -t 'adds two'   # only tests whose name matches
```

If milon is only in the project, put `npx`, `pnpm` or `bunx` in front: `npx milon button`, `pnpm milon button`, `bunx milon button`.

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
