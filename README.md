<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="design/logo/svg/horizontal-on-dark.svg">
  <img src="design/logo/svg/horizontal-black.svg" alt="milon" width="280">
</picture>

**A fast test runner for Vitest projects that lives in your editor's terminal.**

Rust engine · 1.2x to 4.6x faster than `vitest run` in the projects we measured · same tests, same config · reruns when you save · plain text in CI

[npm](https://www.npmjs.com/package/milon-cli) · [Quick start](#quick-start) · [A quick tour](#a-quick-tour) · [How it works](#how-it-works) · [In CI](#in-ci)

**English** · [Português (Brasil)](README.pt-BR.md)

<br>

<img src=".github/assets/milon-demo.webp" alt="A recording of milon: 17 tests pass, a change to the cart breaks one, Enter opens the failure with its source line and diff, and after the fix everything passes again" width="100%">

</div>

<br>

milon shows your tests in the terminal panel of Cursor, VS Code or Zed. It takes a few lines at the bottom, puts what broke at the top of the list, and opens the diff when you press Enter.

In a terminal of 100 x 30 or more, it fills the window and shows the selected result next to the list. What was there comes back when you leave.

<img src=".github/assets/milon-full-screen.webp" alt="milon in a large terminal: the list on the left, and the failure of the selected file on the right with its source line and diff" width="100%">

Its engine is written in Rust and has its own `vi`, `expect`, mocks, snapshots and coverage report, made to give the same results as Vitest 4.1 and 5. Your tests and config stay as they are. It needs Node.js 22.15 or newer and the Vite of your project.

Personal, open-source project (MIT, see [LICENSE](LICENSE)). milon is not affiliated with the Vitest team.

> **Early work.** [Some projects](#what-still-runs-in-vitest) still run in Vitest's own engine.

## Quick start

In a project that uses Vitest, with nothing to install:

| | |
|---|---|
| npm | `npx milon-cli` |
| pnpm | `pnpm dlx milon-cli` |
| Bun | `bunx milon-cli` |

The package is `milon-cli` and the command is `milon`.

Tried it? [Tell me how it went](https://github.com/di0rio/milon/discussions/71), even if it did not work.

## A quick tour

<table>
<tr>
<td width="50%"><img src=".github/assets/milon-failure.webp" alt="A failed test with its error, the source line and the diff between 90 and 99.9"></td>
<td width="50%"><img src=".github/assets/milon-filter.webp" alt="The list filtered by the letters c, o, u"></td>
</tr>
<tr>
<td><b>The failure, on one screen.</b> Enter shows the error, the line that failed and the diff. Esc goes back to the same row.</td>
<td><b>Type to filter.</b> By file or by test name. Tab runs the selected file again.</td>
</tr>
<tr>
<td width="50%"><img src=".github/assets/milon-slow.webp" alt="The time split into environment, setup, import and tests, then the slowest files"></td>
<td width="50%"><img src=".github/assets/milon-commands.webp" alt="The list of commands that opens when you type a slash"></td>
</tr>
<tr>
<td><b>Where the time goes.</b> <code>/slow</code> splits it into environment, setup, import and tests, and lists the slowest files.</td>
<td><b>Commands on <code>/</code>.</b> Run everything, only what failed, update snapshots or stop the run.</td>
</tr>
</table>

<sub>Real captures of milon 0.1.0 on a small example project, drawn from its terminal output.</sub>

## Install

Add it to the project:

| | |
|---|---|
| npm | `npm install -D milon-cli` |
| pnpm | `pnpm add -D milon-cli` |
| Bun | `bun add -d milon-cli` |

Use it as your test script. It opens in your terminal and runs once in CI:

```json
{
  "scripts": {
    "test": "milon"
  }
}
```

Or install it for every project:

| | |
|---|---|
| npm | `npm install -g milon-cli` |
| pnpm | `pnpm add -g milon-cli` |
| Bun | `bun add -g milon-cli` |

It works on Linux (x64, ARM), macOS (Apple silicon, Intel) and Windows (x64, which also runs on ARM). It comes with the binary of your system only, about 5 MB to download, and you do not need Rust. The binary is an optional package, so do not install with `--omit=optional`. Node.js must be installed, also when you use Bun, because the tests run in it.

## Use it

```sh
milon                 # opens, and runs the affected tests when you save
milon button          # only files whose path contains "button"
milon -t 'adds two'   # only tests whose name matches
milon --bail 1        # stop at the first failed test
milon -u              # writes new and changed snapshots, then exits
milon --coverage      # runs once and measures coverage
milon a.test.ts:12    # only the test on that line
milon --project unit  # only this project of the config
milon --inspect-brk   # one file at a time, and waits for your debugger
milon related src/cart.ts   # runs once, only the tests that load the file
milon --until-fail a.test.ts   # runs it again and again until it fails
```

`milon --help` lists the rest: `--config`, `--exclude`, `--tags-filter`, `--max-workers`, `--test-timeout`, `--retry`, `--silent`, `--environment` and `--pass-with-no-tests`. They win over the config. `--root` runs the project of another folder.

To find a test that only fails sometimes, `milon --until-fail a.test.ts` runs the file up to 100 times and stops at the first failure, with its error and its output. `--until-fail=500` changes the limit. A `retry` in the config is off meanwhile, because it would hide such a failure, but one in the test itself still counts. Type tests are left out, and no coverage is measured. With `sequence.shuffle`, all of the runs have the same order. A test that only fails on a busy computer may never fail alone: then leave out the name of the file, and all of them run each time.

A script that calls `vitest` also works with `milon`, because it takes `--run`, `--watch=false`, `--testNamePattern`, `--reporter`, `--outputFile` and `--coverage.*` too. It also takes flags that only change the config: `--globals`, `--pool`, `--dir`, `--mode`, `--hookTimeout`, `--maxConcurrency`, `--allowOnly`, `--sequence.shuffle`, `--typecheck`, `--no-isolate`, `--no-file-parallelism`, `--no-coverage` and `--no-color`.

If milon is only in the project, put `npx`, `pnpm` or `bunx` in front: `npx milon-cli button`, `pnpm milon button`, `bunx milon-cli button`. `npx` and `bunx` look for a package with the name you type, so there it is `milon-cli`.

| Key | What it does |
|---|---|
| type | filter by file or test name |
| `↑` `↓` | move |
| `Enter` | read the failure: diff, source and place |
| `Tab` | run that file again |
| `/` | commands: `all`, `failed`, `slow`, `output`, `update`, `stop`, `quit` |
| `Esc` | clear or go back |
| `Ctrl-C` | quit with exit code `130`, after the teardown of `globalSetup`. Press it again to quit at once |

`/update` writes the snapshots of the files that failed. It does not look at files that passed, so to remove the snapshots that no test uses any more, run `milon run -u`.

A test that never ends does not lock milon. `/stop` replaces the engine after 3 seconds and names the file.

## In CI

In CI and in pipes, milon runs once and prints plain text. `milon run` does the same anywhere, and `--json` prints one event per line. [Reports for other tools](docs/reports.md) describes that format, and how the JUnit report differs from the one of Vitest.

In GitHub Actions, failures also show up next to the code of the pull request, and the page of the job gets a summary. As in Vitest, the summary goes away when `reporters` leaves out `github-actions`, or sets `jobSummary.enabled: false` for it.

For the test page of your CI, `milon run --junit report.xml` writes a JUnit report. Without the flag, it goes where your config says: the `outputFile` of the `junit` reporter, or `test.outputFile`. The other options of that reporter are not read.

`milon run --changed` runs only the tests that load a file you did not commit yet, and `--changed=origin/main` also counts the commits of your branch. Everything runs when the config, a lockfile, a `package.json`, a `tsconfig`, an `.env` file or a file in `forceRerunTriggers` changed. With `--coverage`, the report has only the changed files, as in Vitest. In CI, the checkout needs the history: `fetch-depth: 0` in `actions/checkout`.

`milon run --since-last-run` needs no git. It leaves out the files that passed and whose code did not change since then, so the second run of a project that is all green does nothing. It compares the code itself, with the config, the packages and the snapshots, and not dates. A test that reads other files by itself, or variables that the config does not name, has to be run without the flag. In a CI, and with a config that milon cannot follow, every test runs and milon says so. It measures no coverage.

To split a run between machines, give each one a part: `milon run --shard 1/3`, `2/3` and `3/3`. Together they run every file once. The files are divided like in Vitest, by name and not by how long they take. `--shard-times` below changes that.

To get one result at the end, keep each part with `--save` and put them together:

```sh
milon run --shard 1/3 --save parts --coverage   # on each machine, with its own part
milon merge parts --junit report.xml            # at the end, with the files of all parts
```

`milon merge` prints one summary, writes one coverage report and checks the coverage thresholds. It fails when a test failed or when a part is missing. Saving a part again starts a new run, and removes the old parts from that folder.

Only merge parts that you trust. The paths in them decide which files the coverage report shows and where it writes, so in CI do not merge parts from the pull request of a stranger in a job that has secrets.

When some files are much slower than others, one machine ends long after the rest. Split by time instead:

```sh
milon merge parts --times test-times.json                        # writes how long each file took
milon run --shard 1/3 --shard-times test-times.json --save parts # from the next run on
```

Every machine needs the same file, so commit it. With different ones, some tests would run nowhere: `milon merge` then fails and says so. Write it again now and then. A new file counts like a usual one until you do.

The first run in a project compiles the packages. Keep the folder between CI runs, and the next ones skip that:

```yaml
- uses: actions/cache@v6
  with:
    path: ~/.cache/milon
    key: milon-${{ runner.os }}-${{ github.sha }}
    restore-keys: milon-${{ runner.os }}-
```

On macOS the folder is `~/Library/Caches/milon`, and on Windows `~/AppData/Local/milon`. In a CI, milon never keeps the config in the folder, because it can hold secrets, and reads it each time. It knows a CI by the variable `CI`, or by the ones of Azure Pipelines, TeamCity, Jenkins and AWS CodeBuild.

`CI` counts with any value, also `CI=false`, as in Vitest: a missing snapshot then fails instead of being written. Leave the variable out to turn that off.

| Exit code | Meaning |
|---|---|
| `0` | passed |
| `1` | tests failed, coverage is below its threshold, or a teardown failed |
| `2` | could not run |
| `130` | interrupted, also with `Ctrl-C` in the interface |

## How it works

<picture>
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/milon-how-it-works-light.svg">
  <img src=".github/assets/milon-how-it-works-dark.svg" alt="milon is one Rust binary that finds, compiles and schedules the tests and shows the results. It sends files to warm Node.js processes, which run them with milon's own vi, expect and snapshots and send back what passed and failed." width="100%">
</picture>

Rust finds the test files, compiles TypeScript and JSX, follows the imports, keeps the result in a cache, decides what runs where and watches for changes. Node.js only runs the compiled code, in processes that stay warm. Every test file still gets its own modules, globals and page, so nothing passes from one to the next.

Some files need the plugins of your project: `.vue`, `.svelte`, `?worker`, or any file when a plugin can change it. Your own Vite compiles those, in a process of its own, and Rust does everything else. For Vue, Svelte and suffixes, the result goes to the cache. For other plugins, and for Svelte with options in the config, it does not, because milon cannot know what they read, so that process starts in each run.

A test that hangs or crashes takes its process down, not the interface.

### How fast

| Project | milon | milon, first run | `vitest run` | `--no-isolate` | `--pool=vmThreads` |
|---|---|---|---|---|---|
| zustand (React, jsdom) | **0.55 s** | 1.15 s | 1.70 s | 1.76 s | fails |
| jotai (React, jsdom) | **1.48 s** | 2.11 s | 6.78 s | fails | 4.57 s |
| Svelte Testing Library (jsdom) | **2.12 s** | 2.48 s | 5.10 s | 4.31 s | 4.47 s |
| ufo (Node, type tests) | **0.64 s** | 0.85 s | 0.96 s | 0.97 s | 1.09 s |
| NestJS config (Node, plugins) | **10.28 s** | 10.35 s | 14.24 s | fails | fails |
| h3 (Node, type tests) | **3.55 s** | 3.96 s | 4.22 s | fails | fails |

Medians of 5 alternating runs of version 0.4.0 on Linux, on a computer with 16 threads. A project where one file or the type compiler takes most of the time gains little, as h3 does. The first run has no cache, and that is what a CI without a saved cache gets.

Without isolation, files share what others changed, so some projects fail. In a project of small files that allows it, `--no-isolate` can be as fast as milon.

Repeat it with `node compare/compare.mjs --time`. The same script compares the results: of more than 25,000 tests in 11 open source projects, one differed. It has to end in 30 ms, and it can take longer when all processors are busy. See the [list](docs/gaps.md#how-it-was-compared).

### What still runs in Vitest

milon switches to Vitest's own engine and says why when a project uses browser mode, benchmarks, `isolate: false`, a pool other than `forks` and `threads`, a custom environment, a custom `runner` or `sequence.sequencer`, `watchTriggerPatterns` while it watches, projects with different `ssr.resolve.conditions`, coverage with a provider other than V8, or a Vitest older than 4.1. The [full list](docs/gaps.md#runs-in-vitests-own-engine) also has rarer options. `--engine vitest` forces it.

Type tests (`typecheck.enabled`) also need Vitest and TypeScript, but only they run there. The other tests stay in milon's engine, and both results come as one.

This is the only part that needs the package `vitest`. Without it, milon still runs the other projects, by the rules of Vitest 5. The [list of differences](docs/gaps.md) says what else is missing.

When the config has several projects and only some need that, the others stay in milon's engine. All of them go to Vitest when they have to wait for each other or share something: `groupOrder`, a limit in `maxWorkers`, a random order, a `globalSetup`, `--coverage`, `--shard`, `--bail` or `--inspect-brk`.

Vitest's reporters do not run in milon. A JUnit report is written by milon itself, and it names any other reporter that your config or `--reporter` asks for.

### The code

| Path | What |
|---|---|
| `crates/native` | The engine. `worker.mjs` is the part that runs inside Node.js. |
| `crates/protocol` | Messages between milon and a test engine. No I/O. |
| `crates/core` | Run state built from events, the engine process, and the Vitest adapter. |
| `crates/tui` | The interface. `app.rs` is the state, `view.rs` draws it, `theme.rs` has every colour. |
| `crates/cli` | The `milon` command and the plain text output. |

## The name

Milo of Croton was a wrestler in ancient Greece. He is said to have carried a calf every day until it was a bull. The logo is that bull standing in a discus, and its horns, legs and head form an M.

## Contributing

```sh
npm ci --prefix fixtures
cargo run -- --root path/to/your/project
```

Before committing (CI runs the same):

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

[AGENTS.md](AGENTS.md) maps the code, for people and for coding agents, and says how a release works. [What always has to be true](docs/invariants.md) lists the rules that a change must not break, and how each one is checked. Report a vulnerability as [SECURITY.md](SECURITY.md) says, not in an issue.

## License

MIT, see [LICENSE](LICENSE).
