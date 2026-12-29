//! The JUnit report, which most CI systems can show. Same shape as Vitest's own.

use std::{
    fmt::Write,
    fs, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use milon_core::state::{FilePhase, FileState, RunState};
use milon_protocol::{Annotation, Status, Stream, TestError};

pub fn write(path: &Path, state: &RunState) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let origin = format!(
        r#"timestamp="{}" hostname="{}""#,
        timestamp(SystemTime::now()),
        attribute(&hostname()),
    );
    fs::write(path, report(state, &origin))
}

fn hostname() -> String {
    #[cfg(unix)]
    let name = nix::unistd::gethostname().ok();
    #[cfg(not(unix))]
    let name = std::env::var_os("COMPUTERNAME");
    name.map_or_else(
        || "localhost".into(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// As JUnit writes it, in UTC: `2026-12-28T08:37:03.000Z`.
fn timestamp(now: SystemTime) -> String {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let (seconds, days) = (since.as_secs() % 86_400, since.as_secs() / 86_400);
    // Counted from a first of March, so that a leap day is the last one of its year.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        since.subsec_millis(),
    )
}

/// `origin` holds the attributes that say when and where it ran.
fn report(state: &RunState, origin: &str) -> String {
    let mut suites = String::new();
    let (mut tests, mut failures, mut time) = (0, 0, 0.0);
    for (id, file) in &state.files {
        let suite = Suite::of(&id.path, file);
        tests += suite.tests;
        failures += suite.failures;
        time += file.timings.tests;
        let _ = writeln!(
            suites,
            r#"  <testsuite name="{}" {origin} tests="{}" failures="{}" errors="0" skipped="{}" time="{}">"#,
            attribute(&id.path),
            suite.tests,
            suite.failures,
            suite.skipped,
            seconds(file.timings.tests),
        );
        suites += &suite.cases;
        for (stream, element) in [
            (Stream::Stdout, "system-out"),
            (Stream::Stderr, "system-err"),
        ] {
            let lines = file.logs.iter().filter(|(from, _)| *from == stream);
            let lines: Vec<_> = lines.map(|(_, line)| escape(line)).collect();
            if !lines.is_empty() {
                let text = lines.join("\n");
                let _ = writeln!(suites, "    <{element}>{text}</{element}>");
            }
        }
        suites += "  </testsuite>\n";
    }

    let errors = state.errors.len();
    if errors > 0 {
        let _ = writeln!(
            suites,
            r#"  <testsuite name="unhandled errors" {origin} tests="{errors}" failures="0" errors="{errors}" skipped="0" time="0">"#
        );
        for unhandled in &state.errors {
            let TestError { name, message, .. } = &unhandled.error;
            let title = format!("{name}: {message}");
            let place = unhandled.path.as_deref().unwrap_or("unhandled errors");
            let body = problem("error", &unhandled.error);
            suites += &case(place, &title, 0.0, &body);
        }
        suites += "  </testsuite>\n";
    }

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"milon\" tests=\"{}\" failures=\"{failures}\" errors=\"{errors}\" time=\"{}\">\n{suites}</testsuites>\n",
        tests + errors,
        seconds(time),
    )
}

#[derive(Default)]
struct Suite {
    cases: String,
    tests: usize,
    failures: usize,
    skipped: usize,
}

impl Suite {
    fn of(path: &str, file: &FileState) -> Self {
        let mut suite = Self::default();
        for test in &file.tests {
            let body = match test.status {
                Status::Passed => String::new(),
                Status::Skipped => "      <skipped/>\n".into(),
                Status::Failed => problems(&test.errors),
            };
            let body = body + &properties(&test.annotations);
            suite.add(
                test.status,
                case(path, &test.path.join(" > "), test.duration_ms, &body),
            );
        }
        // What broke outside any test, such as an import.
        if !file.errors.is_empty() {
            suite.add(
                Status::Failed,
                case(path, path, 0.0, &problems(&file.errors)),
            );
        }
        if !matches!(file.phase, FilePhase::Finished(_)) {
            let body = "      <skipped message=\"This file did not run\"/>\n";
            suite.add(Status::Skipped, case(path, path, 0.0, body));
        }
        suite
    }

    fn add(&mut self, status: Status, case: String) {
        self.tests += 1;
        self.failures += usize::from(status == Status::Failed);
        self.skipped += usize::from(status == Status::Skipped);
        self.cases += &case;
    }
}

fn case(file: &str, name: &str, duration_ms: f64, body: &str) -> String {
    let head = format!(
        r#"    <testcase classname="{}" name="{}" time="{}""#,
        attribute(file),
        attribute(name),
        seconds(duration_ms),
    );
    if body.is_empty() {
        format!("{head}/>\n")
    } else {
        format!("{head}>\n{body}    </testcase>\n")
    }
}

fn properties(annotations: &[Annotation]) -> String {
    if annotations.is_empty() {
        return String::new();
    }
    let mut out = "      <properties>\n".to_owned();
    for Annotation { kind, message, .. } in annotations {
        let _ = writeln!(
            out,
            r#"        <property name="{}" value="{}"/>"#,
            attribute(kind),
            attribute(message),
        );
    }
    out + "      </properties>\n"
}

fn problems(errors: &[TestError]) -> String {
    if errors.is_empty() {
        // Without this element, the test would count as passed.
        return "      <failure/>\n".into();
    }
    errors
        .iter()
        .map(|error| problem("failure", error))
        .collect()
}

fn problem(element: &str, error: &TestError) -> String {
    let mut text = format!("{}: {}", error.name, error.message);
    if let Some(diff) = &error.diff {
        let _ = write!(text, "\n\n{diff}");
    }
    for at in &error.stack {
        let _ = write!(text, "\n    at {}:{}:{}", at.path, at.line, at.column);
    }
    format!(
        "      <{element} message=\"{}\" type=\"{}\">{}</{element}>\n",
        attribute(&error.message),
        attribute(&error.name),
        escape(&text),
    )
}

fn seconds(milliseconds: f64) -> String {
    format!("{:.6}", milliseconds / 1000.0)
}

fn attribute(text: &str) -> String {
    // A reader turns plain line breaks and tabs into spaces here.
    escape(text).replace('\n', "&#10;").replace('\t', "&#9;")
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            '\n' | '\t' => out.push(letter),
            // XML cannot hold these in any form, and one of them makes the file unreadable.
            '\u{fffe}' | '\u{ffff}' => {}
            _ if letter.is_control() => {}
            _ => out.push(letter),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use milon_protocol::{Event, FileId, Location, Stream, TestReport, Timings};

    use super::*;

    fn id(path: &str) -> FileId {
        FileId {
            path: path.into(),
            project: None,
        }
    }

    #[test]
    fn a_time_is_written_as_a_date() {
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_400, "2000-02-29T00:00:00.000Z"),
            (1_735_689_599, "2024-12-31T23:59:59.000Z"),
            (1_798_457_823, "2026-12-28T11:37:03.000Z"),
        ] {
            let at = UNIX_EPOCH + std::time::Duration::from_secs(seconds);
            assert_eq!(timestamp(at), expected);
        }
    }

    #[test]
    fn every_kind_of_result() {
        let error = TestError {
            name: "Error".into(),
            message: "a < b\n\"c\" \u{1b}& d".into(),
            diff: Some("- 1\n+ 2".into()),
            stack: vec![Location {
                path: "a.test.ts".into(),
                line: 3,
                column: 5,
            }],
        };
        let test = |name: &str, status, errors| Event::TestFinished {
            file: id("a.test.ts"),
            test: TestReport {
                id: name.into(),
                path: vec!["group".into(), name.into()],
                status,
                duration_ms: 1.5,
                // Tests that passed after a retry keep their errors.
                flaky: status == Status::Passed,
                errors,
                annotations: vec![Annotation {
                    kind: "issue".into(),
                    message: "see #1".into(),
                    at: None,
                }],
                ..TestReport::default()
            },
        };
        let mut state = RunState::default();
        for event in [
            Event::RunStarted {
                files: vec![id("a.test.ts"), id("never.test.ts")],
                complete: true,
                joins: false,
            },
            Event::Log {
                stream: Stream::Stdout,
                text: "<printed>".into(),
                file: Some(id("a.test.ts")),
            },
            Event::Log {
                stream: Stream::Stderr,
                text: "oh no".into(),
                file: Some(id("a.test.ts")),
            },
            test("passes", Status::Passed, vec![error.clone()]),
            test("fails", Status::Failed, vec![error]),
            test("waits", Status::Skipped, vec![]),
            Event::FileFinished {
                file: id("a.test.ts"),
                status: Status::Failed,
                errors: vec![],
                timings: Timings {
                    tests: 3.0,
                    ..Timings::default()
                },
                obsolete: vec![],
            },
        ] {
            state.apply(&event);
        }
        assert_eq!(
            report(&state, r#"hostname="ci""#),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="milon" tests="4" failures="1" errors="0" time="0.003000">
  <testsuite name="a.test.ts" hostname="ci" tests="3" failures="1" errors="0" skipped="1" time="0.003000">
    <testcase classname="a.test.ts" name="group &gt; passes" time="0.001500">
      <properties>
        <property name="issue" value="see #1"/>
      </properties>
    </testcase>
    <testcase classname="a.test.ts" name="group &gt; fails" time="0.001500">
      <failure message="a &lt; b&#10;&quot;c&quot; &amp; d" type="Error">Error: a &lt; b
&quot;c&quot; &amp; d

- 1
+ 2
    at a.test.ts:3:5</failure>
      <properties>
        <property name="issue" value="see #1"/>
      </properties>
    </testcase>
    <testcase classname="a.test.ts" name="group &gt; waits" time="0.001500">
      <skipped/>
      <properties>
        <property name="issue" value="see #1"/>
      </properties>
    </testcase>
    <system-out>&lt;printed&gt;</system-out>
    <system-err>oh no</system-err>
  </testsuite>
  <testsuite name="never.test.ts" hostname="ci" tests="1" failures="0" errors="0" skipped="1" time="0.000000">
    <testcase classname="never.test.ts" name="never.test.ts" time="0.000000">
      <skipped message="This file did not run"/>
    </testcase>
  </testsuite>
</testsuites>
"#
        );
    }

    /// Every day until the year 2400, against a calendar that only counts.
    #[test]
    fn every_day_has_its_date() {
        let (mut year, mut month, mut day) = (1970, 1, 1);
        for days in 0..157_054 {
            let at = UNIX_EPOCH + std::time::Duration::from_secs(days * 86_400 + 86_399);
            let expected = format!("{year:04}-{month:02}-{day:02}T23:59:59.000Z");
            assert_eq!(timestamp(at), expected);
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let length = match month {
                2 => 28 + i32::from(leap),
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            day += 1;
            if day > length {
                (month, day) = (month + 1, 1);
            }
            if month > 12 {
                (year, month) = (year + 1, 1);
            }
        }
        assert_eq!((year, month, day), (2400, 1, 1));
    }

    proptest::proptest! {
        /// One wrong character, and a CI cannot read the whole file.
        #[test]
        fn any_text_gives_a_report_that_can_be_read(
            texts in proptest::collection::vec(proptest::collection::vec(proptest::prelude::any::<char>(), 0..12), 8)
        ) {
            let texts: Vec<_> = texts.into_iter().map(String::from_iter).collect();
            let [path, name, kind, message, diff, note, log, group]: [String; 8] = texts.try_into().unwrap();
            let error = TestError { name: kind.clone(), message: message.clone(), diff: Some(diff), stack: vec![] };
            let mut state = RunState::default();
            state.apply(&Event::Log { stream: Stream::Stdout, text: log, file: Some(id(&path)) });
            state.apply(&Event::TestFinished {
                file: id(&path),
                test: TestReport {
                    path: vec![group, name],
                    status: Status::Failed,
                    errors: vec![error.clone()],
                    annotations: vec![Annotation { kind, message: note, at: None }],
                    ..TestReport::default()
                },
            });
            state.errors.push(milon_protocol::UnhandledError { path: Some(path.clone()), error });
            let text = report(&state, r#"hostname="ci""#);
            let document = roxmltree::Document::parse(&text);
            proptest::prop_assert!(document.is_ok(), "{:?} {text}", document.err());
            let document = document.unwrap();
            let readable = |text: &str| text.chars().filter(|it| !it.is_control() && !matches!(it, '\u{fffe}' | '\u{ffff}')).collect::<String>();
            let suite = document.descendants().find(|it| it.has_tag_name("testsuite")).unwrap();
            proptest::prop_assert_eq!(readable(suite.attribute("name").unwrap()), readable(&path));
            let failure = document.descendants().find(|it| it.has_tag_name("failure")).unwrap();
            proptest::prop_assert_eq!(readable(failure.attribute("message").unwrap()), readable(&message));
        }
    }
}
