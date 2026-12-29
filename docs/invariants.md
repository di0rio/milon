# What always has to be true

These rules are easy to break and hard to notice, because a wrong answer looks like a right one. This list says how each one is checked. Tests with random input use the same numbers each time, so a failure comes back. `PROPTEST_CASES=10000 cargo test` looks further, and so do `CASES=5000` for globs and `SEEDS=5000` for `expect`.

How sure a check is:

- **Proved**: true for every input.
- **Exhausted**: every case up to a size was tried.
- **Searched**: random input found no case against it. That is no proof.

| Rule | How sure | Where |
|---|---|---|
| Parts of `--shard` hold every file once, and differ by one file at most | Proved, see below. The code is exhausted up to 40 files in 44 parts | `session.rs` |
| Rust and `vitest_adapter.mjs` split in the same way | Exhausted for 7 counts, with names that JavaScript and Rust sort differently | `session.rs` |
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
