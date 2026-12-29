# What always has to be true

These rules are easy to break and hard to notice, because a wrong answer looks like a right one. This list says how each one is checked. Tests with random input use the same numbers each time, so a failure comes back. `PROPTEST_CASES=10000 cargo test` looks further, and so do `CASES=5000` for globs and `SEEDS=5000` for `expect`.

How sure a check is:

- **Proved**: true for every input.
- **Exhausted**: every case up to a size was tried.
- **Searched**: random input found no case against it. That is no proof.
- **By example**: only the cases that somebody thought of.

| Rule | How sure | Where |
|---|---|---|
| Parts of `--shard` hold every file once, and differ by one file at most | Proved, see below. The code is exhausted up to 40 files in 44 parts | `session.rs` |
| Rust and `vitest_adapter.mjs` split in the same way | Exhausted for 7 counts, with names that JavaScript and Rust sort differently, with and without times | `session.rs` |
| With `--shard-times`, parts hold every file once, and differ by the longest file at most | Searched | `session.rs` |
| Two engines look like one run, whichever ends first | Exhausted for one run: every pair of results in every order | `engine.rs` |
| While watching, a run always ends, also when the compiler of the type tests starts one by itself | Exhausted for 9 ways in which an order can meet such runs, in every order with up to 2 runs of the native engine | `engine.rs` |
| A date in the JUnit report is right | Exhausted for each day until 2400 | `junit.rs` |
| A glob finds, leaves out and imports the same files as `tinyglobby`, or Vitest runs the project | Searched | `glob.rs` |
| `expect` passes, fails and explains like Vitest | Searched, 390,000 answers | `fixtures/parity/src/random.test.ts` |
| Nothing passes between test files of one process | Exhausted for the public modules and classes of Node.js, not for what hangs on a single method | `fixtures/isolation` |
| An event is one line and comes back the same | Searched | `protocol/src/lib.rs` |
| Any text gives a JUnit report that XML readers accept | Searched | `junit.rs` |
| A test name cannot start a command of GitHub Actions or leave its line | Searched | `report.rs` |
| No key, event or window size breaks the interface | Searched | `view.rs` |
| `join` undoes `relative` | Searched | `glob.rs` |
| Parts put together by `milon merge` say the same as one run | Searched | `properties.rs` |
| Any filter, `-t` and `--shard` runs the same tests in both engines | Searched | `properties.rs` |
| A used cache says the same as a new one, whatever changed in between | Searched | `properties.rs` |
| `--since-last-run` runs each test whose code, setup, mocks, snapshots or config changed | By example | `since_last_run_leaves_out_what_would_pass_again` in `cli/tests/vitest.rs` |
| Ctrl-C at any moment ends milon and all its processes | Searched, 100 moments | `properties.rs` |
| `OWN`, `PRINTERS` and `CLOUDS` are the same in each place | Compared | `cli/tests/vitest.rs` |

## Proof: no file is lost between shards

There are `n` files in one order that every machine agrees on, and `c` parts. With `n = q * c + r` and `0 <= r < c`, part `i + 1` goes from `start(i)` to `start(i + 1)`, where `start(i) = i * q + min(i, r)`.

1. `start(0) = 0`, and `start(c) = c * q + r = n`. So nothing is left out at the ends.
2. A part ends where the next one starts. So nothing is lost or repeated between them.
3. `start(i + 1) - start(i)` is `q + 1` when `i < r` and else `q`. So no part has a negative size, and sizes differ by one at most.

The order is the same everywhere because it only depends on the hash of the path and on the project name, compared by bytes, and no two files share both. Z3 agrees with 1 to 3 for all integers.

## What the search found

Each of these gave a wrong answer in silence. They are fixed, with a test.

- What a test changed in `tty`, `vm`, `cluster`, `dgram`, `http2` and other modules of Node.js was still there in the next file. So was a property that became read-only, and another prototype. The test for this never noticed, because an open port gave each file a process of its own.
- `exclude: ['**/x']` left out every folder, and `exclude: ['**.test.ts']` missed the ones in folders.
- `include: ['a.test.ts|b.test.ts']` found nothing, and `a/**` did not find a file called `a`.
- With type tests and no file to run, the exit code depended on which engine ended first.
- With type tests, an order that met a run of the compiler left the interface at "running" until the next save.
- Vitest and milon split project names with some letters differently, so a file could be in no part.
- A folder called `..a` lost its dots.
- A tab in a test name became a space in the JUnit report.

## Past bugs and the rule that covers them now

There are 63 fixes up to version 0.4.1. A rule for all input can only cover the ones that break a rule, and the others stay with the test of their case. The table says which rule looks for that kind of bug. Nobody brought each bug back to see the rule fail, so the tests that came with the fixes stay too.

| Rule | Fixes |
|---|---|
| A glob or a choice finds the same files | `bb8edcf` `1c2ca4b` `f6ca9b5` `00eff0d` `9f5aa78` |
| Nothing passes between files | `b50db47` `942e226` `94d559a` `664d38e` `5aaf9db` |
| A used cache says the same as a new one | `ca3b388` `cf87d1a` `a04d691` `eadd409` `2b87448` |
| Parts say the same as one run | `7227b34` `7aef86e` `e37a2ed` `9fdca4d` |
| Two engines look like one run | `2c316a5` `18bbe3c` `3245185` |
| Ctrl-C ends everything | `7b097bc` `7d8ba91` `d72fa38` `dfe7ec0` `24098ad` |
| Nothing breaks the interface | `9d7429d` `7a0a074` `b61a83c` |
| Lists are the same in each place | `7ad894a` `6c720da` `53ab2ba` |

Not a rule for all input, so tested by example:

- **How one feature of Vite, Vitest or a package behaves**: `3b81342` `a691030` `c9bf1c4` `53d39e2` `c0a7d28` `17fd2b2` `e7e7127` `08370b3` `240c615` `d126c23` `8e63ba8` `f679402` `29d3ec3` `126033b` `20387e8` `7f3ed88` `72af9a6` `53e961d` `ffc05b8`. `compare/` runs real projects for the ones that nobody thought of.
- **Something of Windows**, tested by the CI there: `d76f10b` `01f99aa` `88ebe9d` `8ddd346`.
- **The package and its files**, tested by `npm/try.mjs` or by `pack.mjs` itself: `6bac26b` `42b4bab` `b9a3581`.
- **The cache folder**: `94faacc` `5c0d6af`.
- **Only words**: `167f823` `60031fc`.
