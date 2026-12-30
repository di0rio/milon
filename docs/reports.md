# Reports for other tools

## `--json`

`milon run --json` prints one JSON object per line. `--save` keeps the same lines in a file, after a first line about the part (`protocol`, `index`, `count`, `coverage`, and `times`, which changes with the file of `--shard-times`).

A run starts with `ready`. Before it there can only be a `warning`, when Vitest runs the project, or a `fatal`, which ends everything. The `protocol` of `ready` is the version of this format, now `1`. It goes up when a tool that reads the old format would misread the new one. New fields and new types of events can come without that, so ignore what you do not know.

When milon finds out during a run that only Vitest can do it, a `warning` says so and another `run_started` follows, without a `run_finished` in between. Then forget the results since the first one. A `run_started` with `joins` is different: it adds files to the run, and the results stay.

Every event has a `type`:

| `type` | Fields |
|---|---|
| `ready` | `protocol`, `engine` (`milon` or `vitest`), `engine_version`, `reports` |
| `run_started` | `files`, `complete` (these are all the test files), `joins` (more files of the same run) |
| `file_started` | `file` |
| `test_finished` | `file`, `test` |
| `file_finished` | `file`, `status`, `errors` (outside any test, such as a failed import), `timings`, `obsolete` (names of unused snapshots) |
| `file_interrupted` | `file`. It has no result, because the run stopped before |
| `file_removed` | `path`. Only while watching |
| `log` | `stream` (`stdout` or `stderr`), `text`, `file` or `null` |
| `warning` | `message` |
| `run_finished` | `outcome` (`passed`, `failed` or `interrupted`), `duration_ms`, `errors` |
| `fatal` | `message`. milon could not run the tests |

- `reports` is what the config asks for: `junit` (the path of that report, or `null`), `ignored` (the reporters that milon does not run) and `github_summary` (`null` when the reporters leave out `github-actions`). In a file of `--save`, the flags of the command count too.
- `file` has a `path` from the root, with `/` on every system, and a `project` when the project has a name.
- `test` has `id`, `path` (the names of the `describe` blocks, then its own), `status`, `duration_ms`, `flaky` (passed only after a retry), `errors`, `kind` (`usual`, `todo` or `expected_failure`), `note` (why it skipped itself) and `annotations` (`kind`, `message`, `at`).
- `status` is `passed`, `failed` or `skipped`.
- An error has `name`, `message`, `diff` or `null`, and `stack`, a list of places with `path`, `line` and `column`.
- The `errors` of `run_finished` happened outside any test. Each one has an `error` and a `path`, the test file that ran at that moment, or `null`.
- `timings` has `environment`, `setup`, `import` and `tests`, in milliseconds.

With `--until-fail`, the same process runs the tests again and again: each `run_finished` that passed is followed by the `run_started` of the next run, up to the last one. A JUnit report has only that last run.

A run without a test file prints `run_started` without files, and ends with the exit code 2.

## `--junit`

The file has the suites, tests, names, counts, `timestamp`, `hostname` and properties of the JUnit reporter of Vitest. These differences stay:

| | milon | Vitest |
|---|---|---|
| Name of the whole report | `milon` | `vitest tests` |
| Output of the tests | `system-out` and `system-err` of the file, also what it printed while it loaded | Of each test, without what the file printed while it loaded |
| An error in a hook of a `describe` | A failure with the name of the file | A failure with the name of the `describe` |
| Errors outside any test | The suite `unhandled errors`, with the test file as `classname` | The suite `vitest unhandled errors`, which is also the `classname` |
| A file that did not run | A skipped test that says so | Missing |

The options of Vitest's reporter, such as `classnameTemplate`, are not read.
