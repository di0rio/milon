//! The JUnit report, which most CI systems can show. Same shape as Vitest's own.

use std::{fmt::Write, fs, io, path::Path};

use milon_core::state::{FilePhase, FileState, RunState};
use milon_protocol::{Status, TestError};

pub fn write(path: &Path, state: &RunState) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, report(state))
}

fn report(state: &RunState) -> String {
    let mut suites = String::new();
    let (mut tests, mut failures, mut time) = (0, 0, 0.0);
    for (id, file) in &state.files {
        let suite = Suite::of(&id.path, file);
        tests += suite.tests;
        failures += suite.failures;
        time += file.timings.tests;
        let _ = writeln!(
            suites,
            r#"  <testsuite name="{}" tests="{}" failures="{}" errors="0" skipped="{}" time="{}">"#,
            attribute(&id.path),
            suite.tests,
            suite.failures,
            suite.skipped,
            seconds(file.timings.tests),
        );
        suites += &suite.cases;
        if !file.logs.is_empty() {
            let _ = writeln!(
                suites,
                "    <system-out>{}</system-out>",
                escape(&file.logs.join("\n"))
            );
        }
        suites += "  </testsuite>\n";
    }

    let errors = state.errors.len();
    if errors > 0 {
        let _ = writeln!(
            suites,
            r#"  <testsuite name="unhandled errors" tests="{errors}" failures="0" errors="{errors}" skipped="0" time="0">"#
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
    // A reader turns plain line breaks into spaces here.
    escape(text).replace('\n', "&#10;")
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
            report(&state),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="milon" tests="4" failures="1" errors="0" time="0.003000">
  <testsuite name="a.test.ts" tests="3" failures="1" errors="0" skipped="1" time="0.003000">
    <testcase classname="a.test.ts" name="group &gt; passes" time="0.001500"/>
    <testcase classname="a.test.ts" name="group &gt; fails" time="0.001500">
      <failure message="a &lt; b&#10;&quot;c&quot; &amp; d" type="Error">Error: a &lt; b
&quot;c&quot; &amp; d

- 1
+ 2
    at a.test.ts:3:5</failure>
    </testcase>
    <testcase classname="a.test.ts" name="group &gt; waits" time="0.001500">
      <skipped/>
    </testcase>
    <system-out>&lt;printed&gt;</system-out>
  </testsuite>
  <testsuite name="never.test.ts" tests="1" failures="0" errors="0" skipped="1" time="0.000000">
    <testcase classname="never.test.ts" name="never.test.ts" time="0.000000">
      <skipped message="This file did not run"/>
    </testcase>
  </testsuite>
</testsuites>
"#
        );
    }
}
