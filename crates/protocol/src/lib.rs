//! Messages exchanged between milon and a test engine.
//!
//! The engine is a separate process. It writes one [`Event`] per line to stdout and
//! reads one [`Command`] per line from stdin. This crate does no I/O.

use serde::{Deserialize, Serialize};

/// Bump on any change an older engine or an older milon would misread.
pub const PROTOCOL_VERSION: u32 = 1;

/// Marks a protocol line. User code can write to the same stdout, so an unmarked line
/// is plain output, even when it happens to be valid JSON.
pub const EVENT_MARKER: char = '\u{1e}';

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Ready {
        protocol: u32,
        engine: String,
        engine_version: String,
        #[serde(default)]
        reports: Reports,
    },
    RunStarted {
        files: Vec<FileId>,
        /// These are all the files there are. Results of any other file are out of date.
        complete: bool,
        /// Another engine already started this run, with files of its own.
        #[serde(default)]
        joins: bool,
    },
    FileStarted {
        file: FileId,
    },
    TestFinished {
        file: FileId,
        test: TestReport,
    },
    FileFinished {
        file: FileId,
        status: Status,
        /// Errors outside any test, such as a failed import.
        errors: Vec<TestError>,
        timings: Timings,
        /// Names of the snapshots that no test uses any more.
        #[serde(default)]
        obsolete: Vec<String>,
    },
    Log {
        stream: Stream,
        text: String,
        /// `None` when the engine cannot tell which file wrote it.
        file: Option<FileId>,
    },
    /// The run was cancelled before this file was done, so it has no result.
    FileInterrupted {
        file: FileId,
    },
    /// The file was deleted while milon was watching.
    FileRemoved {
        path: String,
    },
    /// Something the user must know but did not ask for.
    Warning {
        message: String,
    },
    RunFinished {
        outcome: Outcome,
        duration_ms: f64,
        errors: Vec<UnhandledError>,
    },
    /// The engine cannot continue. It exits after this event.
    Fatal {
        message: String,
    },
}

/// What the reporters in the config leave behind. milon writes these files, not the engine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reports {
    /// Where the JUnit report goes, as an absolute path.
    pub junit: Option<String>,
    /// Reporters that only Vitest can run.
    pub ignored: Vec<String>,
    /// Whether to write the summary of a job in GitHub Actions. `None` when the config has
    /// reporters, but not the one that does it.
    #[serde(default)]
    pub github_summary: Option<bool>,
}

/// What an engine knows from its start, whichever one runs the tests.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Settings {
    /// Also run the affected tests when a file changes.
    pub watch: bool,
    /// Measure coverage, also when the config does not ask for it.
    pub coverage: bool,
    /// Stop after this many failed tests. `None` leaves it to the config, 0 never stops.
    pub bail: Option<usize>,
    /// Run only one part of the files, after everything else chose them.
    pub shard: Option<Shard>,
    /// How long each file takes, to make the parts equally long. From `milon merge --times`.
    pub shard_times: Option<std::path::PathBuf>,
    /// Leave out the files that passed and load the same code as then.
    pub since_last_run: bool,
    /// Keep the coverage in this file for `milon merge`, instead of making the report.
    pub coverage_file: Option<std::path::PathBuf>,
    /// Run nothing but the type tests, because another engine runs the rest.
    pub only_types: bool,
    /// Leave out the type tests.
    pub without_types: bool,
    /// Options of Vitest that win over the config, by the names that `createVitest` takes.
    pub options: serde_json::Map<String, serde_json::Value>,
}

/// One of `count` parts of the test files. The first one is 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Shard {
    pub index: usize,
    pub count: usize,
}

impl std::str::FromStr for Shard {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        text.split_once('/')
            .and_then(|(index, count)| {
                Some(Self {
                    index: index.parse().ok()?,
                    count: count.parse().ok()?,
                })
            })
            .filter(|shard| (1..=shard.count).contains(&shard.index))
            .ok_or_else(|| "write it as 1/3, 2/3 and 3/3".to_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Stops the current run first, if there is one.
    Run {
        /// Exactly these files. When empty, `filters` decides.
        files: Vec<FileId>,
        /// Path filters. Empty runs every file.
        filters: Vec<String>,
        /// Of the files that the filters leave, only those that load one of these. Absolute
        /// paths, with `/`.
        changed: Option<Vec<String>>,
        /// Regular expression matched against full test names.
        name_pattern: Option<String>,
        /// Writes snapshots that differ instead of failing.
        update: bool,
    },
    /// Runs the files with failing snapshots again and writes the new snapshots to disk.
    UpdateSnapshots,
    Cancel,
    Shutdown,
}

/// One file can run once per project (for example `node` and `dom`), so the path alone
/// does not identify it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FileId {
    /// Relative to the root, with `/` on every platform.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TestReport {
    pub id: String,
    /// Suite names from the outermost, then the test name.
    pub path: Vec<String>,
    pub status: Status,
    pub duration_ms: f64,
    /// Passed only after a retry.
    pub flaky: bool,
    pub errors: Vec<TestError>,
    #[serde(default)]
    pub kind: Kind,
    /// Why the test skipped itself.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
}

/// What the status alone does not say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Usual,
    /// Skipped, because nobody wrote it yet.
    Todo,
    /// `test.fails`: it passed because it failed.
    ExpectedFailure,
}

/// What a test said with `annotate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    /// `notice`, `warning`, `error` or a word of the test's own.
    pub kind: String,
    pub message: String,
    pub at: Option<Location>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Passed,
    Failed,
    #[default]
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestError {
    pub name: String,
    pub message: String,
    pub diff: Option<String>,
    /// Frames in the project, the closest one first.
    pub stack: Vec<Location>,
}

/// An error outside any test, such as a rejection that nobody caught.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnhandledError {
    /// The test file that ran at that moment, when the engine knows it.
    pub path: Option<String>,
    pub error: TestError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub path: String,
    pub line: u32,
    pub column: u32,
}

/// Where the time of one file went, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Timings {
    pub environment: f64,
    pub setup: f64,
    pub import: f64,
    pub tests: f64,
}

/// Reads one line of engine stdout. `None` means the line is not a protocol line.
pub fn decode_event(line: &str) -> Option<Result<Event, serde_json::Error>> {
    line.strip_prefix(EVENT_MARKER).map(serde_json::from_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_without_the_marker_is_plain_output() {
        assert!(decode_event(r#"{"type":"fatal","message":"printed by a test"}"#).is_none());
    }

    #[test]
    fn marked_line_is_an_event() {
        let line = format!("{EVENT_MARKER}{}", r#"{"type":"fatal","message":"boom"}"#);
        assert_eq!(
            decode_event(&line).unwrap().unwrap(),
            Event::Fatal {
                message: "boom".into()
            }
        );
    }

    #[test]
    fn a_shard_is_one_of_its_parts() {
        assert_eq!("2/3".parse(), Ok(Shard { index: 2, count: 3 }));
        for wrong in ["", "1", "0/3", "4/3", "0/0", "1/", "a/b", "-1/3", "1/2/3"] {
            assert!(wrong.parse::<Shard>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn marked_garbage_is_an_error() {
        assert!(decode_event("\u{1e}{nope").unwrap().is_err());
    }

    use proptest::prelude::*;

    fn text() -> impl Strategy<Value = String> {
        prop::collection::vec(any::<char>(), 0..12).prop_map(String::from_iter)
    }

    fn location() -> impl Strategy<Value = Location> {
        (text(), any::<u32>(), any::<u32>()).prop_map(|(path, line, column)| Location {
            path,
            line,
            column,
        })
    }

    fn error() -> impl Strategy<Value = TestError> {
        let stack = prop::collection::vec(location(), 0..3);
        (text(), text(), prop::option::of(text()), stack).prop_map(
            |(name, message, diff, stack)| TestError {
                name,
                message,
                diff,
                stack,
            },
        )
    }

    fn event() -> impl Strategy<Value = Event> {
        let file = || {
            (text(), prop::option::of(text())).prop_map(|(path, project)| FileId { path, project })
        };
        let status = || prop::sample::select(vec![Status::Passed, Status::Failed, Status::Skipped]);
        let time = || (0u32..100_000_000).prop_map(|it| f64::from(it) / 1000.0);
        let test = (
            (
                text(),
                prop::collection::vec(text(), 0..3),
                status(),
                time(),
                any::<bool>(),
            ),
            prop::collection::vec(error(), 0..2),
            prop::sample::select(vec![Kind::Usual, Kind::Todo, Kind::ExpectedFailure]),
            prop::option::of(text()),
            prop::collection::vec((text(), text(), prop::option::of(location())), 0..2),
        )
            .prop_map(
                |((id, path, status, duration_ms, flaky), errors, kind, note, notes)| {
                    let annotations = notes.into_iter();
                    let annotations =
                        annotations.map(|(kind, message, at)| Annotation { kind, message, at });
                    TestReport {
                        id,
                        path,
                        status,
                        duration_ms,
                        flaky,
                        errors,
                        kind,
                        note,
                        annotations: annotations.collect(),
                    }
                },
            );
        let unhandled = (prop::option::of(text()), error())
            .prop_map(|(path, error)| UnhandledError { path, error });
        prop_oneof![
            (
                prop::collection::vec(file(), 0..4),
                any::<bool>(),
                any::<bool>()
            )
                .prop_map(|(files, complete, joins)| Event::RunStarted {
                    files,
                    complete,
                    joins
                }),
            file().prop_map(|file| Event::FileStarted { file }),
            (file(), test).prop_map(|(file, test)| Event::TestFinished { file, test }),
            (
                file(),
                status(),
                prop::collection::vec(error(), 0..2),
                time(),
                prop::collection::vec(text(), 0..2)
            )
                .prop_map(|(file, status, errors, tests, obsolete)| {
                    Event::FileFinished {
                        file,
                        status,
                        errors,
                        timings: Timings {
                            tests,
                            ..Timings::default()
                        },
                        obsolete,
                    }
                }),
            (text(), prop::option::of(file()), any::<bool>()).prop_map(|(text, file, out)| {
                Event::Log {
                    stream: if out { Stream::Stdout } else { Stream::Stderr },
                    text,
                    file,
                }
            }),
            (
                prop::sample::select(vec![Outcome::Passed, Outcome::Failed, Outcome::Interrupted]),
                time(),
                prop::collection::vec(unhandled, 0..2),
            )
                .prop_map(|(outcome, duration_ms, errors)| Event::RunFinished {
                    outcome,
                    duration_ms,
                    errors,
                }),
        ]
    }

    proptest! {
        /// `milon merge` reads what `--save` wrote, one event for each line.
        #[test]
        fn an_event_is_one_line_and_comes_back_the_same(event in event()) {
            let line = format!("{EVENT_MARKER}{}", serde_json::to_string(&event).unwrap());
            prop_assert_eq!(line.lines().count(), 1);
            prop_assert_eq!(decode_event(&line).unwrap().unwrap(), event);
        }

        #[test]
        fn a_line_never_stops_the_reader(line in text()) {
            let _ = decode_event(&line);
            let _ = decode_event(&format!("{EVENT_MARKER}{line}"));
        }
    }
}
