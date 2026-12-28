//! Wording shared by the plain output and the interface.

use milon_protocol::{FileId, Kind, TestReport};

use crate::state::RunState;

/// milon can wait for a teardown or for its cache, so this names neither.
pub const STILL_FINISHING: &str = "Still finishing. Ctrl-C leaves without waiting.";

pub fn duration(ms: f64) -> String {
    if ms < 1000.0 {
        format!("{ms:.0}ms")
    } else if ms < 60_000.0 {
        format!("{:.1}s", ms / 1000.0)
    } else {
        let seconds = (ms / 1000.0) as u64;
        format!("{}m {}s", seconds / 60, seconds % 60)
    }
}

/// Files run at the same time, but the tests of one file do not. So a slow one decides how long
/// the whole run takes.
pub fn slow_file(state: &RunState, run_ms: f64) -> Vec<String> {
    let Some((id, file)) = state.slow_file(run_ms) else {
        return vec![];
    };
    let time = duration(file.timings.tests);
    let mut lines = vec![format!(
        "The tests of {} took {time} of these {}, one after the other. The slowest ones:",
        file_name(id),
        duration(run_ms),
    )];
    let tests = file.slowest_tests().into_iter();
    lines.extend(tests.map(|test| {
        let name = test.path.join(" > ");
        format!("  {:>6}  {name}", duration(test.duration_ms))
    }));
    lines.push("In more than one file, they could run at the same time.".into());
    lines
}

pub fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// What a test wants the reader to know besides its status.
pub fn remark(test: &TestReport) -> Option<&str> {
    match test.kind {
        Kind::Usual => test.note.as_deref(),
        Kind::Todo => Some("todo"),
        Kind::ExpectedFailure => Some("failed, as expected"),
    }
}

pub fn file_name(file: &FileId) -> String {
    match &file.project {
        Some(project) => format!("[{project}] {}", file.path),
        None => file.path.clone(),
    }
}
