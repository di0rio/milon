# AGENTS.md

Map of this repository for coding agents. `README.md` explains milon to its users. If this file and the code disagree, the code wins: fix this file in the same change.

## What it is

milon runs the tests of Vitest projects. One Rust binary finds, compiles and schedules the tests and shows the results. Node.js processes run them with milon's own `vi`, `expect` and snapshots.

- npm package: `milon-cli`. Command: `milon`, with `milon-cli` as a second name for `npx` and `bunx`.
- Needs Node.js 22.15 and the Vite of the project. The native engine follows the rules of Vitest 4.1 or 5, whichever the project has, and of 5 when it has none. Older ones, and what milon does not support, run in Vitest's own engine.
- Two modes: the interface (`milon`), which watches, and one run with plain text (`milon run`, CI, pipes and flags such as `--json`).

## Commands

```sh
npm ci --prefix fixtures                  # once, the tests need it
cargo run -- --root path/to/a/project     # the interface
cargo run -- run --root fixtures/basic    # one run. This fixture has failures on purpose
cargo test -p milon-native                # one crate
cargo test --test vitest junit            # end-to-end tests with "junit" in the name
```

Before you call a change done (CI runs the same on Linux, macOS and Windows):

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

## Map

Dependencies go one way: `cli` > `tui` > `core` > `native` > `protocol`.

| Path | What |
|---|---|
| `crates/protocol/src/lib.rs` | `Event`, `Command`, `Settings`. No I/O |
| `crates/core/src/engine.rs` | Starts an engine, and falls back to Vitest |
| `crates/core/src/state.rs` | `RunState`, built only from events. No clock, no I/O |
| `crates/core/src/text.rs` | Wording shared by the plain output and the interface |
| `crates/core/src/vitest_adapter.mjs` | Vitest's own engine, translated to the protocol |
| `crates/tui/src/app.rs` | What the interface knows and how it reacts. No terminal, no clock |
| `crates/tui/src/view.rs` | Turns the state into lines |
| `crates/tui/src/theme.rs` | Every colour, mark and distance |
| `crates/cli/src/main.rs` | Flags, exit codes, and the run without the interface |
| `crates/cli/src/report.rs`, `junit.rs`, `git.rs`, `merge.rs` | Plain text, `--junit`, `--changed`, `milon merge` |
| `npm/` | The package: `pack.mjs` builds `milon-cli` and one package for each system, with the binary and the licences of the Rust packages. `try.mjs` installs and tries them. `targets.json` lists the systems |
| `fixtures/` | Small Vitest projects for the tests |
| `compare/` | Runs real projects in both engines, and measures them with `--time` |
| `docs/reports.md` | The format of `--json`, `--save` and `--junit`. Tools depend on it |
| `docs/gaps.md` | Where milon and Vitest still differ. Keep it true |
| `docs/invariants.md` | What always has to be true, and how each rule is checked |
| `design/`, `DESIGN.md` | Rules of the interface, the logo, and the log of decisions |

The native engine, `crates/native/src`:

| File | What |
|---|---|
| `session.rs` | Decides what runs, where and when. Start here |
| `config.mjs` | Opens a project as Vitest does: its Vite, its config, defaults and `test.projects`. `probe`, `setup`, `vite`, `logs` and `coverage` share it |
| `probe.rs`, `probe.mjs` | Asks `config.mjs` for the config, says what is not supported, and caches the answer |
| `config.rs` | The answer of `probe.mjs` as Rust types |
| `glob.rs` | Finds the test files |
| `resolve.rs` | Finds the file behind an import |
| `transform.rs`, `expand.rs` | Compile one file. `expand.rs` does `import.meta.glob` and `import()` with a template |
| `mocks.rs` | Moves `vi.mock()` and `vi.hoisted()` above the imports |
| `graph.rs` | Every file that a test can load, compiled |
| `pack.rs` | All code of packages in one cached script |
| `worker.rs`, `worker.mjs` | One Node.js process that runs test files. The `.mjs` is the part inside Node.js |
| `runtime/` | What a test file uses: `runner`, `expect`, `spy`, `timers`, `snapshot`, `modules` (runs compiled files and mocks), `environment` (jsdom and others). `chai.mjs` is a copy of chai |
| `setup.rs`, `setup.mjs` | `globalSetup` and its teardown, in a process of their own |
| `vite.rs`, `vite.mjs` | Compiles with the project's own Vite what Rust cannot, and `graph.rs` keeps the result |
| `start.mjs` | Starts `worker.mjs` with what V8 compiled before |
| `thread.mjs` | Runs `worker.mjs` in a thread, for `pool: 'threads'` |
| `logs.mjs` | Asks the `onConsoleLog` of the config about each log |
| `coverage.mjs`, `reports.mjs` | The coverage report, and the reporters of the config |
| `watch.rs` | Notices saved files |
| `seen.rs` | What each file loaded when it last passed, for `--since-last-run` |

## How a run goes

1. `cli` starts `Engine`, which starts the native engine on its own thread.
2. `probe` reads the config. When something is not supported, `Engine` starts Vitest instead, repeats the orders, and warns with the reason. When only some projects or the type tests need it, Vitest runs those next to the native engine, and `Side` in `engine.rs` makes one run of both.
3. `session` finds the files, compiles them with their imports, and sends them to workers that stay warm.
4. Workers send events back, one JSON per line after the character `\x1e`. Any other line is output of a test.
5. `RunState` applies the events. The interface and the plain output only read it.

## Rules

- **Same result as Vitest.** When milon cannot do what Vitest does, it must fall back and say why. Never give a different answer in silence. The checks are in `probe.mjs`: `blockers` sends a project to Vitest, and `viteFiles` sends files to its Vite.
- **No code of Vitest runs in the native engine.** `projects_run_without_the_code_of_vitest` breaks it and checks. The exceptions are a config that imports `vitest/config`, and the libraries of `@vitest/coverage-v8`.
- **Vitest 4 and 5 have different rules.** `config.major` in the runtime, `opened.major` in the other scripts. Copy what each version does, and run the tests with both, as the CI does.
- **Read `setTimeout`, `Date`, `Promise` and others once, when a runtime file loads.** Tests replace them.
- **`OWN` is in three places:** `graph.rs`, `worker.mjs` and `config.mjs`. They are the packages that milon answers by itself.
- **Packages that Node.js cannot load are compiled like the project**, as in Vitest: `.ts`, `.css` and ES modules without `"type": "module"`. See `is_loadable` in `resolve.rs`.
- **Nothing passes between test files.** Workers are reused, so new global state has to be restored in `worker.mjs`, or the worker marked `dirty`.
- **No secrets in the cache of a CI.** There, `config.json` is never read or written. `in_ci` in `probe.rs` and `inCi` in `config.mjs` have the same names of variables. Do not cache anything else that comes from the config or from variables, such as what plugins compiled.
- **The cache holds code that runs.** Never put it in a folder that other users can write to. `create_folder` refuses one that belongs to someone else, except for root.
- **A failed cache write never stops a run.** On Windows another process, such as an antivirus, can hold a file open, and then removing it fails too. Ignore the error, without a `catch` that can throw again. See `savePackages` in `worker.mjs`.
- **No process stays behind.** Workers have their own process group and end with milon. On Windows a job (`job` in `worker.rs`) ends them when milon is killed. Look at `Drop` before you change how one starts.
- **Paths use `/`** in ids and events, also on Windows. See `glob::slashes` and `real_path`.
- **Changes to messages:** raise `PROTOCOL_VERSION` when an older side would misread them, and change `vitest_adapter.mjs` too.
- **Two copies of the shard logic:** the parts count type tests too, so each engine splits all files and then takes its own. `take_shard` in `session.rs` and `vitest_adapter.mjs` must agree.
- **`build()` in `pack.rs`** lists the sources that decide how packages are compiled. Add a new one there, or old caches stay in use.
- **The adapter replaces a method of Vitest's coverage provider only with its last step kept.** `reportCoverage` ends with `cleanAfterRun`, which frees the lock that Vitest 5 keeps on the folder of the report. `keepForMerge` in `reports.mjs` calls it too. `coverage.mjs` takes and frees the same lock by itself. A lock left behind stops a later run when its process id comes back, which is common on Windows.

## Interface

Read `DESIGN.md` and `design/system.md` before you change how it looks or reacts. In short:

- It must work in 60 x 12, with 256 colours, with `NO_COLOR`, and on light and dark themes.
- Only `theme.rs` names colours. Lime means a passed test and nothing else.
- Plain keys only, because editors keep the shortcuts. The exception is Ctrl-C.
- Show places as `path:line:column`, so that the editor makes a link.

## Tests

- `crates/cli/tests/vitest.rs` runs the real binary on `fixtures`. Most behaviour belongs here, with both `ENGINES`.
- `crates/cli/tests/properties.rs` runs it on projects made at random: filters, parts, the cache and Ctrl-C.
- `crates/cli/tests/terminal.rs` runs it in a pseudo terminal, on Windows too: the interface and Ctrl-C.
- `node compare/compare.mjs` finds what no fixture has. Run it before a release that changes the native engine. It needs `cargo build --release` first.
- `fixtures/parity` compares both engines in detail. Add a case there when you fix a difference.
- A rule for all input is a test with random input (`proptest`), listed in `docs/invariants.md`. For `expect`, add values to `fixtures/parity/src/random.ts`.
- Unit tests stay at the end of their file. Names say the behaviour: `a_package_installed_later_is_found`.
- Many fixtures fail, hang or crash on purpose. Do not fix them.
- Tests run at the same time, so each one needs its own temporary folder and `XDG_CACHE_HOME` when it looks at the cache.

## Style

- Simple English in code, comments, errors and docs. Short sentences.
- Comments say why, not what.
- The smallest correct change. No option or dependency without a need today.
- Errors say what happened, then what to do.
- When users notice a change, update `README.md` and `README.pt-BR.md` together.
- Commits follow Conventional Commits, in English: `fix(native): ...`, `feat: ...`, `ci: ...`.
- `main` only takes pull requests, and only when the check `passed` of `ci.yml` is green.

## Release

`.github/workflows/release.yml` publishes each version of `Cargo.toml` that has no tag yet.

1. Change `version` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and merge both.
2. The workflow tests, builds for every system, and tries the package on each one.
3. When all of that passes, the job `publish` publishes to npm without a token, then creates the tag and the GitHub release. Nobody has to approve it, so merging a new version publishes it.

npm accepts it because of a trusted publisher: repository `di0rio/milon`, workflow `release.yml`, environment `npm`, with direct publishing allowed. A `404` on the `PUT` means that npm did not accept that identity. Never add an npm token instead, and never publish by hand.

Each system in `targets.json` is a package, `milon-cli-<system>`, and needs the same trusted publisher. npm refused `milon-cli-win32-x64` as spam, so that one is `windows-x64`. npm only takes a trusted publisher for a package that exists, so somebody has to publish an empty `0.0.0` of a new system once, before the release that brings it. The binaries are published first: npm skips an optional package that it cannot find, and `milon-cli` alone does not run.

Nobody can move or remove a tag `v*`, or change a release. When a version is wrong, publish a new one.

Versions such as `1.0.0-rc.1` are not supported. Actions are pinned by commit, and updated by hand.
