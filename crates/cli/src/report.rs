//! Plain text output, for CI and pipes. `anstream` removes colour when it is not wanted.

use anstream::{eprintln, println};
use anstyle::{AnsiColor, Style};
use milon_core::{
    state::{Counts, RunState},
    text::{duration, file_name, plural},
};
use milon_protocol::{Event, Status, Stream, TestError};

const PASS: Style = AnsiColor::Green.on_default();
const FAIL: Style = AnsiColor::Red.on_default();
const WARN: Style = AnsiColor::Yellow.on_default();
const DIM: Style = Style::new().dimmed();
const BOLD: Style = Style::new().bold();

pub fn error(message: &str) {
    eprintln!("{FAIL}error:{FAIL:#} {message}");
}

pub fn note(message: &str) {
    eprintln!("{DIM}{message}{DIM:#}");
}

/// A reporter of the config that leaves nothing behind.
pub fn ignored(reporter: &str) {
    let instead = match reporter {
        "junit" => " without a file. Set `test.outputFile` or use --junit",
        "json" => ". `milon run --json` prints its own events",
        _ => "",
    };
    eprintln!("{WARN}warning:{WARN:#} milon does not run the {reporter} reporter{instead}.");
}

pub fn json(event: &Event) {
    println!(
        "{}",
        serde_json::to_string(event).expect("events have only string keys")
    );
}

pub fn progress(event: &Event, state: &RunState) {
    match event {
        Event::FileFinished { file, status, .. } => {
            let (style, mark) = mark(*status);
            let result = &state.files[file];
            println!(
                "{style}{mark}{style:#} {} {DIM}{} {}{DIM:#}",
                file_name(file),
                plural(result.tests.len(), "test"),
                duration(result.duration_ms())
            );
        }
        Event::Log { stream, text, .. } => match stream {
            Stream::Stdout => println!("{text}"),
            Stream::Stderr => eprintln!("{text}"),
        },
        Event::Warning { message } => eprintln!("{WARN}warning:{WARN:#} {message}"),
        _ => {}
    }
}

pub fn summary(state: &RunState, duration_ms: f64) {
    for (id, file) in &state.files {
        for error in &file.errors {
            failure(&file_name(id), error);
        }
        for test in file.failed_tests() {
            let title = format!("{} > {}", file_name(id), test.path.join(" > "));
            for error in &test.errors {
                failure(&title, error);
            }
        }
    }
    for error in &state.errors {
        failure("Unhandled error", &error.error);
    }

    println!();
    let not_run = state.unfinished().count();
    println!(
        "{BOLD}Files{BOLD:#}  {}",
        counts(state.file_counts(), not_run)
    );
    println!("{BOLD}Tests{BOLD:#}  {}", counts(state.test_counts(), 0));
    println!("{BOLD}Time{BOLD:#}   {}", duration(duration_ms));
}

fn failure(title: &str, error: &TestError) {
    println!("\n{FAIL}✗ {title}{FAIL:#}");
    println!("  {}: {}", error.name, error.message.replace('\n', "\n  "));
    for line in error.diff.iter().flat_map(|diff| diff.lines()) {
        let style = match line.as_bytes().first() {
            Some(b'-') => PASS,
            Some(b'+') => FAIL,
            _ => DIM,
        };
        println!("  {style}{line}{style:#}");
    }
    for at in &error.stack {
        println!("  {DIM}at {}:{}:{}{DIM:#}", at.path, at.line, at.column);
    }
}

fn counts(counts: Counts, not_run: usize) -> String {
    let parts: Vec<String> = [
        (counts.failed, "failed", FAIL),
        (counts.passed, "passed", PASS),
        (counts.skipped, "skipped", DIM),
        (counts.flaky, "flaky", WARN),
        (not_run, "not run", WARN),
    ]
    .into_iter()
    .filter(|(count, ..)| *count > 0)
    .map(|(count, label, style)| format!("{style}{count} {label}{style:#}"))
    .collect();
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(", ")
    }
}

fn mark(status: Status) -> (Style, char) {
    match status {
        Status::Passed => (PASS, '✓'),
        Status::Failed => (FAIL, '✗'),
        Status::Skipped => (DIM, '-'),
    }
}
