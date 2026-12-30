//! Plain text output, for CI and pipes. `anstream` removes colour when it is not wanted.

use std::{fs::OpenOptions, io::Write, path::Path};

use anstream::{eprintln, println};
use anstyle::{AnsiColor, Style};
use milon_core::{
    state::{Counts, RunState},
    text::{duration, file_name, plural, slow_file},
};
use milon_protocol::{Event, Kind, Location, Outcome, Status, Stream, TestError, UnhandledError};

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
            let skipped = result
                .tests
                .iter()
                .filter(|test| test.kind == Kind::Usual && test.status == Status::Skipped)
                .count();
            let mut tests = plural(result.tests.len(), "test");
            if skipped > 0 {
                tests += &format!(", {skipped} skipped");
            }
            println!(
                "{style}{mark}{style:#} {} {DIM}{tests} {}{DIM:#}",
                file_name(file),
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

/// What waited until it was known that someone wants to read it.
pub fn all(events: &[Event], state: &RunState) {
    for event in events {
        progress(event, state);
    }
}

/// One run of `--until-fail` that passed.
pub fn round(state: &RunState, round: u32, duration_ms: f64) {
    let tests = counts(state.test_counts(), 0);
    let time = duration(duration_ms);
    println!("{PASS}✓{PASS:#} run {round}  {tests}  {DIM}{time}{DIM:#}");
}

/// How `--until-fail` ended, in the run number `round`.
pub fn rounds(outcome: Outcome, round: u32, rounds: u32) {
    let before = match round - 1 {
        0 => String::new(),
        1 => " The one before it passed.".into(),
        count => format!(" The {count} before it passed."),
    };
    match outcome {
        Outcome::Passed if rounds == 1 => println!("\nThe run passed."),
        Outcome::Passed => println!("\nAll {rounds} runs passed."),
        Outcome::Failed => println!("\n{BOLD}Run {round} of {rounds} failed.{BOLD:#}{before}"),
        Outcome::Interrupted => println!("\nStopped in run {round} of {rounds}.{before}"),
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
    for UnhandledError { path, error } in &state.errors {
        let title = path.as_ref().map_or("Unhandled error".to_owned(), |path| {
            format!("Unhandled error while {path} was running")
        });
        failure(&title, error);
    }

    println!();
    let not_run = state.unfinished().count();
    println!(
        "{BOLD}Files{BOLD:#}  {}",
        counts(state.file_counts(), not_run)
    );
    println!("{BOLD}Tests{BOLD:#}  {}", counts(state.test_counts(), 0));
    if !state.errors.is_empty() {
        println!("{BOLD}Errors{BOLD:#}  {FAIL}{}{FAIL:#}", state.errors.len());
    }
    let obsolete = state.obsolete().count();
    if obsolete > 0 {
        println!(
            "{BOLD}Snapshots{BOLD:#}  {WARN}{obsolete} obsolete{WARN:#}  {DIM}-u removes them{DIM:#}"
        );
        for (file, name) in state.obsolete() {
            println!("  {DIM}{} > {name}{DIM:#}", file_name(file));
        }
    }
    println!("{BOLD}Time{BOLD:#}   {}", duration(duration_ms));
    let slow = slow_file(state, duration_ms);
    if !slow.is_empty() {
        println!("\n{DIM}{}{DIM:#}", slow.join("\n"));
    }
}

pub fn in_github() -> bool {
    std::env::var_os("GITHUB_ACTIONS").is_some_and(|on| on == "true")
}

/// Adds the result to the page of the job on GitHub, where other steps can write too.
pub fn github_summary(state: &RunState) {
    let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY").filter(|path| !path.is_empty()) else {
        return;
    };
    let written = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(markdown(state).as_bytes()));
    if let Err(error) = written {
        eprintln!("{WARN}warning:{WARN:#} could not write the summary of the GitHub job: {error}");
    }
}

fn markdown(state: &RunState) -> String {
    let line = |counts: Counts, not_run| {
        parts(counts, not_run)
            .map(|(count, label, _)| match label {
                "failed" => format!("❌ **{count} failed**"),
                "passed" => format!("✅ **{count} passed**"),
                _ => format!("{count} {label}"),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let mut text = format!(
        "## milon test report\n\n- **Files**: {}\n",
        line(state.file_counts(), state.unfinished().count())
    );
    let tests = line(state.test_counts(), 0);
    if !tests.is_empty() {
        text += &format!("- **Tests**: {tests}\n");
    }
    if !state.errors.is_empty() {
        text += &format!("- **Errors**: ❌ **{}**\n", state.errors.len());
    }
    let mut flaky = state
        .files
        .iter()
        .flat_map(|(id, file)| file.tests.iter().map(move |test| (id, test)))
        .filter(|(_, test)| test.flaky)
        .peekable();
    if flaky.peek().is_some() {
        text += "\n### Flaky tests\n\nThese passed only after a retry.\n\n";
    }
    for (id, test) in flaky {
        // A name must not end the code that it is in.
        let name = format!("{} > {}", file_name(id), test.path.join(" > "))
            .replace('`', "'")
            .replace(['\r', '\n'], " ");
        text += &format!("- `{name}`\n");
    }
    text + "\n"
}

/// Shows failures and annotations next to the code of a pull request on GitHub.
pub fn github(state: &RunState, root: &Path) {
    for (id, file) in &state.files {
        for error in &file.errors {
            println!(
                "{}",
                command("error", &file_name(id), error, &id.path, root)
            );
        }
        for test in &file.tests {
            let title = format!("{} > {}", file_name(id), test.path.join(" > "));
            if test.status == Status::Failed {
                for error in &test.errors {
                    println!("{}", command("error", &title, error, &id.path, root));
                }
            }
            for note in &test.annotations {
                let level = match note.kind.as_str() {
                    level @ ("warning" | "error") => level,
                    _ => "notice",
                };
                println!(
                    "{}",
                    workflow(
                        level,
                        &title,
                        &note.message,
                        note.at.as_ref(),
                        &id.path,
                        root
                    )
                );
            }
        }
    }
    for UnhandledError { path, error } in &state.errors {
        let path = path.as_deref().unwrap_or_default();
        println!("{}", command("error", "Unhandled error", error, path, root));
    }
}

fn command(level: &str, title: &str, error: &TestError, path: &str, root: &Path) -> String {
    let mut text = format!("{}: {}", error.name, error.message);
    if let Some(diff) = &error.diff {
        text += "\n\n";
        text += diff;
    }
    workflow(level, title, &text, error.stack.first(), path, root)
}

/// One command of GitHub Actions. Test names and messages must not be able to start another.
fn workflow(
    level: &str,
    title: &str,
    text: &str,
    at: Option<&Location>,
    path: &str,
    root: &Path,
) -> String {
    let data = |text: &str| {
        text.replace('%', "%25")
            .replace('\r', "%0D")
            .replace('\n', "%0A")
    };
    let property = |text: &str| data(text).replace(':', "%3A").replace(',', "%2C");
    let path = at.map_or(path, |at| &at.path);
    let mut place = String::new();
    if !path.is_empty() {
        place = format!("file={},", property(&root.join(path).to_string_lossy()));
    }
    if let Some(at) = at {
        place += &format!("line={},col={},", at.line, at.column);
    }
    format!("::{level} {place}title={}::{}", property(title), data(text))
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

/// What there is to count, and how to show it.
fn parts(counts: Counts, not_run: usize) -> impl Iterator<Item = (usize, &'static str, Style)> {
    [
        (counts.failed, "failed", FAIL),
        (counts.passed, "passed", PASS),
        (counts.expected_failures, "expected failure", PASS),
        (counts.skipped, "skipped", DIM),
        (counts.todo, "todo", DIM),
        (counts.flaky, "flaky", WARN),
        (not_run, "not run", WARN),
    ]
    .into_iter()
    .filter(|(count, ..)| *count > 0)
}

fn counts(counts: Counts, not_run: usize) -> String {
    let parts: Vec<String> = parts(counts, not_run)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_cannot_start_another_command() {
        let at = Location {
            path: "a.test.ts".into(),
            line: 3,
            column: 5,
        };
        let text = "50%\n::error::other";
        assert_eq!(
            workflow("error", "a, b: c", text, Some(&at), "x", Path::new("/p")),
            format!(
                "::error file={},line=3,col=5,title=a%2C b%3A c::50%25%0A::error::other",
                Path::new("/p").join("a.test.ts").display()
            )
        );
    }

    proptest::proptest! {
        /// GitHub reads one command for each line, and takes `%`, `:` and `,` for its own.
        #[test]
        fn a_command_says_exactly_what_it_was_given(
            title in proptest::collection::vec(proptest::prelude::any::<char>(), 0..12),
            text in proptest::collection::vec(proptest::prelude::any::<char>(), 0..12),
        ) {
            let (title, text) = (String::from_iter(title), String::from_iter(text));
            let line = workflow("error", &title, &text, None, "", Path::new("/p"));
            proptest::prop_assert!(!line.contains(['\n', '\r']));
            let (head, said) = line.strip_prefix("::error title=").unwrap().split_once("::").unwrap();
            let back = |text: &str| {
                let text = text.replace("%2C", ",").replace("%3A", ":");
                text.replace("%0A", "\n").replace("%0D", "\r").replace("%25", "%")
            };
            proptest::prop_assert_eq!(back(head), title);
            proptest::prop_assert_eq!(back(said), text);
        }

        #[test]
        fn a_name_stays_in_its_line_of_the_summary(
            name in proptest::collection::vec(proptest::prelude::any::<char>(), 0..12),
        ) {
            let mut state = RunState::default();
            state.apply(&Event::TestFinished {
                file: milon_protocol::FileId { path: "a".into(), project: None },
                test: milon_protocol::TestReport {
                    path: vec![String::from_iter(name)],
                    status: Status::Passed,
                    flaky: true,
                    ..Default::default()
                },
            });
            let text = markdown(&state);
            proptest::prop_assert_eq!(text.matches('`').count(), 2, "{}", text);
            proptest::prop_assert!(text.lines().last().unwrap().is_empty() || text.lines().last().unwrap().starts_with("- `a > "), "{}", text);
        }
    }
}
