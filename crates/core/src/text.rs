//! Wording shared by the plain output and the interface.

use milon_protocol::{FileId, Kind, TestReport};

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
