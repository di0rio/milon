//! The state of a run, built only from events. No clock, no I/O.

use std::collections::{BTreeMap, HashSet};

use milon_protocol::{
    Event, FileId, Kind, Outcome, Status, Stream, TestError, TestReport, Timings, UnhandledError,
};

#[derive(Debug, Default)]
pub struct RunState {
    pub phase: Phase,
    pub files: BTreeMap<FileId, FileState>,
    pub errors: Vec<UnhandledError>,
    /// Output that belongs to no file.
    pub logs: Vec<String>,
    /// Files in the current or last run. A rerun can be smaller than `files`.
    pub run_total: usize,
    pub run_done: usize,
}

/// Below this, nobody waits long enough to care.
const SLOW_FILE_MS: f64 = 3000.0;

/// A test that prints in a loop must not fill the memory.
const MAX_LOG_LINES: usize = 1000;

fn keep<T>(logs: &mut Vec<T>, lines: impl Iterator<Item = T>) {
    logs.extend(lines);
    let excess = logs.len().saturating_sub(MAX_LOG_LINES);
    logs.drain(..excess);
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Running,
    Finished {
        outcome: Outcome,
        duration_ms: f64,
    },
}

#[derive(Debug, Default)]
pub struct FileState {
    pub phase: FilePhase,
    pub tests: Vec<TestReport>,
    /// Errors outside any test, such as a failed import.
    pub errors: Vec<TestError>,
    pub timings: Timings,
    /// Snapshots that no test uses any more.
    pub obsolete: Vec<String>,
    /// The lines that its tests printed, and where to.
    pub logs: Vec<(Stream, String)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FilePhase {
    #[default]
    Queued,
    Running,
    Finished(Status),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub todo: usize,
    pub expected_failures: usize,
    pub flaky: usize,
}

impl RunState {
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::RunStarted {
                files, joins: true, ..
            } => {
                self.run_total += files.len();
                for file in files {
                    self.files.insert(file.clone(), FileState::default());
                }
            }
            Event::RunStarted {
                files, complete, ..
            } => {
                if *complete {
                    self.files.clear();
                }
                self.phase = Phase::Running;
                // Running another file proves nothing about the file that caused an error.
                self.errors.retain(|error| {
                    let rerun = |path: &String| files.iter().any(|file| file.path == *path);
                    !complete && error.path.as_ref().is_some_and(|path| !rerun(path))
                });
                self.run_total = files.len();
                self.run_done = 0;
                // A rerun of some files keeps the last result of the others on screen.
                for file in files {
                    self.files.insert(file.clone(), FileState::default());
                }
            }
            Event::FileStarted { file } => self.file(file).phase = FilePhase::Running,
            Event::TestFinished { file, test } => self.file(file).tests.push(test.clone()),
            Event::FileFinished {
                file,
                status,
                errors,
                timings,
                obsolete,
            } => {
                // The compiler of the type tests can report a file twice.
                self.run_done = (self.run_done + 1).min(self.run_total);
                let state = self.file(file);
                // The compiler of the type tests can start again within a run. The last word counts.
                let mut seen = HashSet::new();
                state.tests.reverse();
                state.tests.retain(|test| seen.insert(test.id.clone()));
                state.tests.reverse();
                state.phase = FilePhase::Finished(*status);
                state.errors = errors.clone();
                state.timings = *timings;
                state.obsolete.clone_from(obsolete);
            }
            Event::RunFinished {
                outcome,
                duration_ms,
                errors,
            } => {
                self.phase = Phase::Finished {
                    outcome: *outcome,
                    duration_ms: *duration_ms,
                };
                self.errors.extend(errors.iter().cloned());
                for file in self.files.values_mut() {
                    if file.phase == FilePhase::Running {
                        file.phase = FilePhase::Queued;
                    }
                }
            }
            Event::FileInterrupted { file } => *self.file(file) = FileState::default(),
            Event::Log { file, text, stream } => {
                let lines = text.lines().map(str::to_owned);
                match file {
                    Some(file) => {
                        let lines = lines.map(|line| (*stream, line));
                        keep(&mut self.file(file).logs, lines);
                    }
                    None => keep(&mut self.logs, lines),
                }
            }
            Event::FileRemoved { path } => self.files.retain(|file, _| file.path != *path),
            Event::Ready { .. } | Event::Warning { .. } | Event::Fatal { .. } => {}
        }
    }

    pub fn test_counts(&self) -> Counts {
        let mut counts = Counts::default();
        for test in self.files.values().flat_map(|file| &file.tests) {
            match test.kind {
                Kind::Usual => counts.add(test.status),
                Kind::Todo => counts.todo += 1,
                Kind::ExpectedFailure => counts.expected_failures += 1,
            }
            counts.flaky += usize::from(test.flaky);
        }
        counts
    }

    pub fn obsolete(&self) -> impl Iterator<Item = (&FileId, &String)> {
        self.files
            .iter()
            .flat_map(|(id, file)| file.obsolete.iter().map(move |name| (id, name)))
    }

    /// Files that did not finish are in no bucket.
    pub fn file_counts(&self) -> Counts {
        let mut counts = Counts::default();
        for file in self.files.values() {
            if let FilePhase::Finished(status) = file.phase {
                counts.add(status);
            }
        }
        counts
    }

    /// Files without a result.
    pub fn unfinished(&self) -> impl Iterator<Item = &FileId> {
        self.files
            .iter()
            .filter(|(_, file)| !matches!(file.phase, FilePhase::Finished(_)))
            .map(|(id, _)| id)
    }

    /// A file whose tests were most of the run, when others could have shared its time.
    pub fn slow_file(&self, run_ms: f64) -> Option<(&FileId, &FileState)> {
        let (id, file) = self
            .files
            .iter()
            .max_by(|a, b| a.1.timings.tests.total_cmp(&b.1.timings.tests))?;
        let slow = file.timings.tests;
        (self.files.len() > 1 && slow >= SLOW_FILE_MS && slow > run_ms * 0.6).then_some((id, file))
    }

    fn file(&mut self, id: &FileId) -> &mut FileState {
        self.files.entry(id.clone()).or_default()
    }
}

impl FileState {
    pub fn duration_ms(&self) -> f64 {
        let t = &self.timings;
        t.environment + t.setup + t.import + t.tests
    }

    pub fn slowest_tests(&self) -> Vec<&TestReport> {
        let mut tests: Vec<_> = self.tests.iter().collect();
        tests.sort_by(|a, b| b.duration_ms.total_cmp(&a.duration_ms));
        tests.truncate(3);
        tests
    }

    pub fn failed_tests(&self) -> impl Iterator<Item = &TestReport> {
        self.tests
            .iter()
            .filter(|test| test.status == Status::Failed)
    }
}

impl Counts {
    fn add(&mut self, status: Status) {
        match status {
            Status::Passed => self.passed += 1,
            Status::Failed => self.failed += 1,
            Status::Skipped => self.skipped += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(path: &str) -> FileId {
        FileId {
            path: path.into(),
            project: None,
        }
    }

    fn finished(path: &str, status: Status) -> Event {
        Event::TestFinished {
            file: id(path),
            test: TestReport {
                id: "1".into(),
                path: vec!["works".into()],
                status,
                duration_ms: 1.0,
                ..TestReport::default()
            },
        }
    }

    #[test]
    fn a_file_that_is_most_of_the_run_is_found() {
        let mut state = RunState::default();
        for (path, tests) in [("a", 5000.0), ("b", 1000.0)] {
            state.apply(&Event::FileFinished {
                file: id(path),
                status: Status::Passed,
                errors: vec![],
                timings: Timings {
                    tests,
                    ..Timings::default()
                },
                obsolete: vec![],
            });
        }
        assert_eq!(state.slow_file(6000.0).unwrap().0, &id("a"));
        // Other files filled the time.
        assert!(state.slow_file(20_000.0).is_none());
        state.files.remove(&id("b"));
        assert!(state.slow_file(6000.0).is_none(), "nothing to share with");
    }

    #[test]
    fn rerun_replaces_only_the_files_it_runs() {
        let mut state = RunState::default();
        for event in [
            Event::RunStarted {
                files: vec![id("a"), id("b")],
                complete: true,
                joins: false,
            },
            finished("a", Status::Failed),
            finished("b", Status::Passed),
            Event::RunStarted {
                files: vec![id("a")],
                complete: false,
                joins: false,
            },
            finished("a", Status::Passed),
        ] {
            state.apply(&event);
        }

        assert_eq!(
            state.test_counts(),
            Counts {
                passed: 2,
                ..Counts::default()
            }
        );
    }

    #[test]
    fn unhandled_error_stays_until_its_own_file_runs_again() {
        let run = |path| Event::RunStarted {
            files: vec![id(path)],
            complete: false,
            joins: false,
        };
        let mut state = RunState::default();
        state.apply(&Event::RunFinished {
            outcome: Outcome::Failed,
            duration_ms: 1.0,
            errors: vec![UnhandledError {
                path: Some("late".into()),
                error: TestError {
                    name: "Error".into(),
                    message: "late".into(),
                    diff: None,
                    stack: vec![],
                },
            }],
        });
        state.apply(&run("other"));
        assert_eq!(state.errors.len(), 1);
        state.apply(&run("late"));
        assert!(state.errors.is_empty());
    }

    #[test]
    fn unfinished_file_is_not_counted_as_a_result() {
        let mut state = RunState::default();
        state.apply(&Event::FileStarted { file: id("a") });
        assert_eq!(state.file_counts(), Counts::default());
    }
}
