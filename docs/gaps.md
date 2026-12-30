# Where milon and Vitest still differ

milon's engine runs no code of Vitest. This list says what it does not do yet, or does in another way. It was made by comparing both engines with Vitest 5.1.2 and 4.1.0.

When you fix or find a difference, change this file and add a case to `fixtures/parity`.

## Runs in Vitest's own engine

milon says the reason and starts Vitest, which must then be installed. Ordered by how many projects it reaches.

| What | Notes |
|---|---|
| Type tests (`typecheck.enabled`) | Only the type tests. The others stay in milon's engine, unless there is a `globalSetup`, `typecheck.only`, or any project that needs Vitest for another reason of this list |
| Browser mode | |
| `isolate: false` | |
| Benchmarks | |
| A custom environment, `runner`, `snapshotEnvironment`, `resolveSnapshotPath` or `sequence.sequencer` | They are written for the engine of Vitest |
| A pool other than `forks` and `threads` | `vmThreads`, `vmForks` and custom ones |
| Coverage with Istanbul or another provider | |
| `coverage.autoAttachSubprocess`, and `coverage.changed` with a `vcsProvider` of its own | |
| `onUnhandledError`, and an `onConsoleLog` that reads the test | |
| `deps.interopDefault: false`, `injectCjsGlobals: false`, `experimental.viteModuleRunner: false` | |
| `watchTriggerPatterns` while it watches | |
| Projects with different `ssr.resolve.conditions` | milon compiles the packages of all projects into one script |
| `sequence.shuffle` and `describe.shuffle` with Vitest 5.2 or newer | It mixes in another way |
| A `globalSetup` that changes the config, uses `onTestsRerun`, or a part of the project that milon does not have | |
| A test that uses domain snapshots, `new EvaluatedModules()` or `bench` of its context, or a package that needs a worker of Vitest, such as `@vitest/web-worker` | Seen while the test runs, so the run starts again |
| Rare forms of globs, such as `a\|b` without a group, `**(a)` or `{1..3}` | [Found by comparing random globs](invariants.md) |
| Vitest older than 4.1 | |

## Missing

- `toBeFasterThan` and `toBeSlowerThan`, which only make sense in benchmarks.
- Without the package `vitest`: `vitest/config` inside a test file. Coverage needs `@vitest/coverage-v8`, because its Istanbul libraries make the report.
- Reporters of Vitest. milon writes JUnit, its own text, and a summary of its own in GitHub Actions. That one does not count the retries of a flaky test, and does not read the other options of `jobSummary`: `title`, `outputPath` and `fileLinks`.

## Different, and seldom noticed

- `--since-last-run` compares code and not dates, so it runs less than Vitest after a save without a change, and more after an old file came back. The tests that Vitest runs, such as type tests, do not look at it, and milon says so. Vitest measures the coverage of the changed files, and milon none.
- With `--inspect-brk`, milon keeps the debugger for all files, and Vitest closes it after each one. When a file needs another process, such as one with another environment, the connection is lost, and the debugger has to attach again.
- A test with a limit of a few milliseconds can fail more often than in Vitest when all files run, because the processors are busy. `--max-workers` with a lower number helps.
- Type tests run at the same time as the others, and Vitest runs them last. So `--bail` does not leave them out, and a coverage report is also written when only a type test failed. The exit code is the same.
- A cleanup that fails in a fixture of the worker fails the run. Vitest can lose that error.
- When an `aroundEach` or `aroundAll` hook returns without waiting for `runTest()` or `runSuite()`, milon waits and gives the real result. Vitest leaves the test as pending, and the run passes even when the test fails later.
- With more parts in `--shard` than test files, milon fails only the parts without a file. Vitest fails all of them.
- Vitest 4.1 throws for `Date()` without `new` after `vi.setSystemTime()`. milon gives the text, as Vitest 5 does.
- With Vitest 4.1 and a config in a folder above, a relative `setupFiles` is only searched from the folder of the run. The run fails and names the file.
- Under an AI agent, Vitest 5 prints a shorter coverage table. milon prints the usual one.
- `import * as it` of a package lists its names in another order and without `module.exports`, and a JSON file also gives names such as `b-c`.
- The stack of an error inside a package shows a place in milon's script of all packages.
- With Vite 7 or older, the coverage of an enum starts at another place than in Vitest.
- Vitest 5.2, now in beta, has tests with `context.random`. milon does not know it yet. The CI runs with the beta to notice such changes early.

## Same result, other words

- Errors of the compiler, such as wrong syntax, and the column of an import that does not exist.
- Messages have no colours, because the interface adds its own.
- With Vitest 4.1, texts follow Vitest 5: diffs of `expect.arrayContaining` and other matchers of this kind, values cut after 40 characters, and names such as `TestTimeoutError`. Titles of `test.each` follow 4.1, because filters and snapshots use them.

## How it was compared

- `fixtures/parity` has more than 300 results in both engines, and `cargo test` compares them. The CI does it with both versions of Vitest. With 4.1 it compares results and not texts.
- The same project in a folder without the package `vitest` gives the same results, except for the test file that imports `vitest/config`.
- `node compare/compare.mjs` runs the tests of eleven open source projects in both engines, each at a fixed commit. The workflow "Compare real projects" does it on Linux, macOS and Windows. On Linux, on 29 December 2026, version 0.4.2 gave every test the same status as Vitest, except for one of Vue core:

| Project | What it adds | Passed | Skipped | Failed in both |
|---|---|---|---|---|
| ufo | Type tests | 491 | 0 | 0 |
| zustand | React, jsdom | 298 | 0 | 0 |
| jotai | React, jsdom | 434 | 0 | 0 |
| h3 | Type tests | 3,600 | 81 | 0 |
| pinia | Vue | 297 | 5 | 0 |
| hono | Several projects | 6,923 | 105 | 8 |
| Vue Test Utils | `.vue` files, with `--pool=forks` | 585 | 0 | 3 |
| Svelte Testing Library | `.svelte` files | 79 | 2 | 0 |
| Vue core | Several projects | 4,389 | 6 | 0 |
| NestJS config | Decorators | 206 | 0 | 0 |
| NestJS | A plugin that can change every file | 8,465 | 0 | 4 |

That test has to end in 30 ms. In five runs of the whole project on 16 threads it failed five times in milon and twice in Vitest. Alone, or with `--max-workers 4`, it passed in milon too. Not compared: browsers.

## Decided against

- **More options in the native engine**, for now. Of about 678,000 public files called `vitest.config`, 1.5 % name the browser mode, 0.9 % Istanbul, 0.7 % `isolate: false`, 0.3 % `vmThreads` or `vmForks` and 0.2 % benchmarks (search of GitHub, 28 December 2026). They run in Vitest with the right result.
- **Splitting one file between workers.** Tests of a file share variables and hooks, and nobody can tell from outside whether they do. milon names the slow file and its slowest tests instead.
- **Another memory allocator** for the Linux build. In ufo, zustand and hono, the build with musl was as fast as one with glibc.
- **More speed in the first run**, besides starting the largest files first. Without a cache, zustand needs 0.14 s for the config, 0.12 s to compile and 0.18 s more than usual until V8 read the packages. No part is large.
