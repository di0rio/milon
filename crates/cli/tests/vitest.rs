//! Runs the real binary against the real Vitest in `fixtures`.
//! Install it first: `npm ci --prefix fixtures`.

use std::{
    collections::BTreeSet,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

use serde_json::Value;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/");

fn command(fixture: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_milon"));
    command.args(["--root", &format!("{FIXTURES}{fixture}")]);
    command
}

fn milon(fixture: &str, args: &[&str]) -> Output {
    command(fixture).args(args).output().unwrap()
}

/// Both engines must give the same answer.
const ENGINES: [&str; 2] = ["--engine=vitest", "--engine=native"];

/// The Vitest of the fixtures. The CI also runs these tests with an older one.
fn vitest_major() -> u32 {
    vitest_version().0
}

fn vitest_version() -> (u32, u32) {
    let package = std::fs::read_to_string(format!("{FIXTURES}node_modules/vitest/package.json"));
    let package: Value = serde_json::from_str(&package.unwrap()).unwrap();
    let mut parts = package["version"].as_str().unwrap().split('.');
    let mut next = || parts.next().unwrap().parse().unwrap();
    (next(), next())
}

/// Older ones compile with esbuild, and do not know some options of the fixtures.
fn vite_major() -> u32 {
    let package = std::fs::read_to_string(format!("{FIXTURES}node_modules/vite/package.json"));
    let package: Value = serde_json::from_str(&package.unwrap()).unwrap();
    let version = package["version"].as_str().unwrap();
    version.split('.').next().unwrap().parse().unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn reports_every_kind_of_result() {
    for engine in ENGINES {
        let output = milon("basic", &[engine]);
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(1), "{engine} {text}");
        assert!(
            text.contains("Files  2 failed, 1 passed"),
            "{engine} {text}"
        );
        assert!(
            text.contains("Tests  1 failed, 2 passed, 1 skipped, 1 flaky"),
            "{engine} {text}"
        );
        assert!(text.contains("at src/fail.test.ts:5:"), "{engine} {text}");
        assert!(
            text.contains("Cannot find module './does-not-exist'"),
            "{engine} {text}"
        );
    }
}

#[test]
fn filters_by_file_and_test_name() {
    for engine in ENGINES {
        let output = milon("basic", &[engine, "pass", "-t", "adds two"]);
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
        assert!(
            text.contains("Tests  1 passed, 2 skipped"),
            "{engine} {text}"
        );
        assert!(text.contains(" 3 tests, 2 skipped "), "{engine} {text}");
    }
}

#[test]
fn no_matching_file_is_an_error() {
    for engine in ENGINES {
        let output = milon("basic", &[engine, "no-such-file"]);
        assert_eq!(output.status.code(), Some(2), "{engine}");
        let output = milon("basic", &[engine, "--update", "no-such-file"]);
        assert_eq!(output.status.code(), Some(2), "{engine}");
    }
}

/// Both files have a test that fails, then one that passes.
#[test]
fn bail_stops_after_enough_failures() {
    for engine in ENGINES {
        for (args, files, tests) in [
            // From the config.
            (
                &[engine][..],
                "Files  1 failed, 1 not run",
                "Tests  1 failed, 1 skipped",
            ),
            (
                &[engine, "--bail=2"],
                "Files  2 failed\n",
                "Tests  2 failed, 1 passed, 1 skipped",
            ),
            (
                &[engine, "--bail=0"],
                "Files  2 failed\n",
                "Tests  2 failed, 2 passed\n",
            ),
        ] {
            let output = milon("bail", args);
            let text = stdout(&output);
            assert_eq!(output.status.code(), Some(1), "{args:?} {text}");
            assert!(text.contains(files), "{args:?} {text}");
            assert!(text.contains(tests), "{args:?} {text}");
            assert!(!stderr(&output).contains("own engine"), "{args:?}");
        }
    }
}

/// Its first test passed, but the file did not.
#[test]
fn a_file_that_bail_cuts_short_did_not_pass() {
    for engine in ENGINES {
        let started = Instant::now();
        // Without the durations of an earlier run, the file that fails always starts first,
        // also where only one fits at a time.
        let cache = std::env::temp_dir().join(format!("milon-bail-{}", std::process::id()));
        let output = command("bail-slow")
            .arg(engine)
            .env("XDG_CACHE_HOME", &cache)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&cache);
        let text = stdout(&output);
        assert!(
            text.contains("Files  1 failed, 1 not run"),
            "{engine} {text}"
        );
        // The slow test takes a minute, so a busy machine still has time to start.
        assert!(started.elapsed() < Duration::from_secs(40), "{engine}");
    }
}

/// One part can run in Vitest and the others in the native engine, so they must agree.
#[test]
fn shards_run_every_file_once_in_both_engines() {
    let files = |args: &[&str]| -> Vec<String> {
        let output = milon(
            "parity",
            &[args, &["--json", "-t", "no such test"]].concat(),
        );
        let text = stdout(&output);
        let started: Value = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .find(|event: &Value| event["type"] == "run_started")
            .unwrap();
        let files = started["files"].as_array().unwrap().iter();
        let mut files: Vec<_> = files.map(|file| file["path"].to_string()).collect();
        files.sort();
        files
    };
    let all = files(&["--engine=native"]);
    let mut seen = vec![];
    for shard in ["--shard=1/3", "--shard=2/3", "--shard=3/3"] {
        let [vitest, native] = ENGINES.map(|engine| files(&[engine, shard]));
        assert_eq!(vitest, native, "{shard}");
        assert!(native.len().abs_diff(all.len() / 3) <= 1, "{shard}");
        seen.extend(native);
    }
    seen.sort();
    assert_eq!(seen, all);
}

/// A project in a git repository of its own.
struct Repository(String);

impl Repository {
    fn new(name: &str) -> Self {
        let it = Self(format!("tmp-{name}"));
        let _ = std::fs::remove_dir_all(it.path(""));
        for (file, text) in [
            ("vitest.config.mjs", "export default {}\n"),
            ("package-lock.json", "{}\n"),
            ("notes.md", "one\n"),
            ("src/a.ts", "export const a = 1\n"),
            ("src/b.ts", "export const b = 1\n"),
            (
                "a.test.ts",
                "import { expect, it } from 'vitest'\nimport { a } from './src/a'\nit('a', () => expect(a).toBeDefined())\n",
            ),
            (
                "b.test.ts",
                "import { expect, it } from 'vitest'\nimport { b } from './src/b'\nit('b', () => expect(b).toBeDefined())\n",
            ),
        ] {
            it.write(file, text);
        }
        it.git(&["init", "--quiet", "--initial-branch=main"]);
        it.commit();
        it
    }

    fn path(&self, file: &str) -> String {
        format!("{FIXTURES}{}/{file}", self.0)
    }

    fn write(&self, file: &str, text: &str) {
        let path = std::path::PathBuf::from(self.path(file));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(self.path(""))
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    }

    fn commit(&self) {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message=x"]);
    }

    /// The exit code, the files that ran, and everything else that was said.
    fn run(&self, args: &[&str]) -> (Option<i32>, Vec<String>, String) {
        let output = milon(&self.0, &[args, &["--json"]].concat());
        let mut files: Vec<_> = stdout(&output)
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["type"] == "file_finished")
            .map(|event| event["file"]["path"].as_str().unwrap().to_owned())
            .collect();
        files.sort();
        (
            output.status.code(),
            files,
            stdout(&output) + &stderr(&output),
        )
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.path(""));
    }
}

#[test]
fn changed_runs_only_the_affected_tests() {
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let project = Repository::new(&format!("changed-{index}"));
        let check = |args: &[&str], expected: &[&str], said: &str| {
            let (code, files, text) = project.run(&[args, &[engine]].concat());
            assert_eq!(files, expected, "{engine} {args:?} {text}");
            assert_eq!(code, Some(0), "{engine} {args:?} {text}");
            assert!(text.contains(said), "{engine} {args:?} {text}");
        };
        let nothing = "Nothing ran";
        check(&["--changed"], &[], nothing);
        project.write("notes.md", "two\n");
        check(&["--changed"], &[], nothing);

        project.write("src/a.ts", "export const a = 2\n");
        check(&["--changed"], &["a.test.ts"], "");
        // The filter still counts, and so does the part of this machine.
        check(&["b.test", "--changed"], &[], nothing);
        let parts: Vec<_> = ["--shard=1/2", "--shard=2/2"]
            .iter()
            .map(|shard| project.run(&["--changed", shard, engine]))
            .collect();
        assert!(parts.iter().all(|part| part.0 == Some(0)), "{parts:?}");
        assert_eq!(parts[0].1.len() + parts[1].1.len(), 1, "{parts:?}");

        project.git(&["checkout", "--quiet", "-b", "feature"]);
        project.commit();
        check(&["--changed"], &[], nothing);
        check(&["--changed=main"], &["a.test.ts"], "");
        // `main` is no filter here, or the change would be missed without a word.
        check(&["test", "--changed", "main"], &["a.test.ts"], "");
        project.write("src/b.ts", "export const b = 2\n");
        check(&["--changed=main"], &["a.test.ts", "b.test.ts"], "");
        check(&["--changed"], &["b.test.ts"], "");

        project.commit();
        project.write(
            "c.test.ts",
            "import { it } from 'vitest'\nit('c', () => {})\n",
        );
        check(&["--changed"], &["c.test.ts"], "");
        project.commit();

        let all = ["a.test.ts", "b.test.ts", "c.test.ts"];
        project.write("package-lock.json", "{ }\n");
        check(&["--changed"], &all, "package-lock.json changed, so every");
        project.commit();
        project.write("vitest.config.mjs", "export default { test: {} }\n");
        check(&["--changed"], &all, "vitest.config.mjs changed, so every");

        let (code, files, text) = project.run(&["--changed=no-such-branch", engine]);
        assert_eq!((code, files.len()), (Some(2), 0), "{engine} {text}");
        assert!(text.contains("no-such-branch"), "{engine} {text}");
    }
}

#[test]
fn changed_notices_the_dependencies_of_another_package() {
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let it = Repository::new(&format!("changed-sibling-{index}"));
        it.write(
            "packages/a/x.test.ts",
            "import { it } from 'vitest'\nit('x', () => {})\n",
        );
        it.write("packages/a/vitest.config.mjs", "export default {}\n");
        it.write("packages/b/package.json", "{}\n");
        it.commit();
        it.write("packages/b/package.json", "{ }\n");
        let output = milon(&format!("{}/packages/a", it.0), &[engine, "--changed"]);
        let text = stdout(&output) + &stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
        assert!(text.contains("x.test.ts"), "{engine} {text}");
    }
}

#[test]
fn coverage_of_changed_files_leaves_out_the_others() {
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let it = Repository::new(&format!("changed-coverage-{index}"));
        it.write(
            "vitest.config.mjs",
            "export default { test: { coverage: { include: ['src/**'], reporter: ['json'] } } }\n",
        );
        it.write(".gitignore", "coverage\n");
        it.commit();
        it.write("src/a.ts", "export const a = 2\n");
        let output = milon(&it.0, &[engine, "--changed", "--coverage"]);
        let text = stdout(&output) + &stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
        let report = std::fs::read(it.path("coverage/coverage-final.json")).unwrap();
        let report: Value = serde_json::from_slice(&report).unwrap();
        let files: Vec<_> = report.as_object().unwrap().keys().collect();
        assert_eq!(files.len(), 1, "{engine} {files:?}");
        assert!(files[0].ends_with("a.ts"), "{engine} {files:?}");
    }
}

/// Its test breaks, which is what the user has to know.
#[test]
fn a_deleted_file_runs_the_tests_that_need_it() {
    let project = Repository::new("deleted");
    std::fs::remove_file(project.path("src/a.ts")).unwrap();
    // Vitest cannot tell which test it was.
    for (engine, expected) in ENGINES
        .into_iter()
        .zip([&["a.test.ts", "b.test.ts"][..], &["a.test.ts"]])
    {
        let (code, files, text) = project.run(&["--changed", engine]);
        assert_eq!(files, expected, "{engine} {text}");
        assert_eq!(code, Some(1), "{engine} {text}");
    }
}

/// For files that tests read by themselves.
#[test]
fn a_rerun_trigger_of_the_config_runs_everything() {
    let project = Repository::new("trigger");
    project.write(
        "vitest.config.mjs",
        "export default { test: { forceRerunTriggers: ['**/data/**'] } }\n",
    );
    project.commit();
    project.write("data/x.json", "{}\n");
    for engine in ENGINES {
        let (code, files, text) = project.run(&["--changed", engine]);
        assert_eq!(files, ["a.test.ts", "b.test.ts"], "{engine} {text}");
        assert_eq!(code, Some(0), "{engine} {text}");
    }
}

/// Windows allows 32767 characters in a command line.
#[test]
fn many_changed_files_reach_both_engines() {
    let project = Repository::new("many");
    for index in 0..2000 {
        project.write(
            &format!("docs/a page with quite a long name in this folder {index}.md"),
            "x\n",
        );
    }
    project.write("src/a.ts", "export const a = 2\n");
    for engine in ENGINES {
        let (code, files, text) = project.run(&["--changed", engine]);
        assert_eq!(files, ["a.test.ts"], "{engine} {text}");
        assert_eq!(code, Some(0), "{engine} {text}");
    }
}

#[test]
fn junit_report_has_every_result() {
    let folder = std::env::temp_dir().join(format!("milon-junit-{}", std::process::id()));
    let path = folder.join("made/on the way/report.xml");
    for engine in ENGINES {
        let output = milon("basic", &[engine, "--junit", path.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(1), "{engine}");
        let report = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        for part in [
            r#"<testsuites name="milon" tests="5" failures="2" errors="0""#,
            r#"<testsuite name="src/pass.test.ts" timestamp="20"#,
            r#"tests="3" failures="0" errors="0" skipped="1""#,
            r#"name="math &gt; adds two numbers""#,
            // It has no test, because an import failed.
            r#"<testcase classname="src/broken-import.test.ts" name="src/broken-import.test.ts""#,
            r#"<failure message="Cannot find module"#,
            r#"type="AssertionError""#,
        ] {
            assert!(report.contains(part), "{engine} {part}\n{report}");
        }
    }
    std::fs::remove_dir_all(folder).unwrap();
}

/// The teardown can have containers to stop.
#[test]
fn a_report_that_cannot_be_written_does_not_skip_the_teardown() {
    for engine in ENGINES {
        let output = command("global-setup")
            // A folder is no place for a file.
            .args([engine, "--junit", FIXTURES])
            .env("DELETE_ME", "1")
            .output()
            .unwrap();
        let errors = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{engine} {errors}");
        assert!(errors.contains("could not write"), "{engine} {errors}");
        assert!(errors.contains("global teardown ran"), "{engine} {errors}");
    }
}

#[test]
fn unhandled_error_fails_a_run_whose_tests_passed() {
    for engine in ENGINES {
        let output = milon("unhandled-error", &[engine]);
        assert_eq!(output.status.code(), Some(1), "{engine}");
        let text = stdout(&output);
        assert!(text.contains("thrown too late"), "{engine} {text}");
        assert!(
            text.contains("Unhandled error while late.test.ts was running"),
            "{engine} {text}"
        );
        assert!(text.contains("Errors  1"), "{engine} {text}");
    }
}

#[test]
fn workers_start_where_vitest_was_started() {
    for engine in ENGINES {
        let output = milon("cwd", &[engine]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {}",
            stdout(&output)
        );
    }
}

/// Babel plugins, and others that can change any file. Vite compiles, and milon runs.
#[test]
fn a_plugin_does_not_need_the_engine_of_vitest() {
    let output = milon("blocked", &["--engine=native"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert_eq!(stderr(&output), "");
}

/// The cache of a CI can be read by others, such as a pull request from a fork.
#[test]
fn a_ci_keeps_no_values_of_variables() {
    let cache = std::env::temp_dir().join(format!("milon-secret-{}", std::process::id()));
    let kept = |variables: &[(&str, &str)]| {
        let output = command("basic")
            .args(["--engine=native", "pass"])
            .env_remove("CI")
            .env("XDG_CACHE_HOME", &cache)
            .envs(variables.iter().copied())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let folder = std::fs::read_dir(cache.join("milon/node_modules"))
            .unwrap()
            .next()
            .unwrap();
        let folder = folder.unwrap().path();
        let compiled = folder.join("vite-0-false.json");
        let kept = [folder.join("config.json"), compiled.clone()].map(|it| it.is_file());
        // For the next run, as if Vite had compiled something.
        std::fs::write(compiled, "{}").unwrap();
        kept.contains(&true)
    };
    let token = ("VITE_TOKEN", "secret");
    assert!(kept(&[token]));
    // Also takes away the one that was there.
    assert!(!kept(&[("CI", "1"), token]));
    assert!(!kept(&[("CI", "1")]));
    // Not every CI sets `CI`.
    assert!(kept(&[token]));
    assert!(!kept(&[("TF_BUILD", "True"), token]));
    std::fs::remove_dir_all(&cache).unwrap();
}

/// `fixtures/parity` is full of traps: mocks, snapshots, state left behind by another file,
/// errors of every kind.
#[test]
fn native_engine_agrees_with_vitest() {
    // milon says what Vitest 5 says. With an older one, only the results are the same.
    let same_text = vitest_major() >= 5;
    // It uses an option that came with Vite 8.
    let unknown_option =
        |event: &Value| vite_major() < 8 && event["file"]["path"] == "src/glob.test.ts";
    let results = |engine| {
        let output = milon("parity", &[engine, "--json"]);
        let mut results = BTreeSet::new();
        for line in stdout(&output).lines() {
            let event: Value = serde_json::from_str(line).unwrap();
            if unknown_option(&event) {
                continue;
            }
            match event["type"].as_str().unwrap() {
                "test_finished" => {
                    let test = &event["test"];
                    let messages: Vec<_> = test["errors"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|_| same_text)
                        .map(|error| {
                            (
                                &error["message"],
                                &error["diff"],
                                &error["stack"][0]["line"],
                            )
                        })
                        .collect();
                    results.insert(format!(
                        "{} {} {} {} {messages:?}",
                        event["file"]["path"], test["path"], test["status"], test["flaky"]
                    ));
                }
                "file_finished" => {
                    // Each compiler explains these two in its own words.
                    let compiled = !["src/glob-error.test.ts", "src/syntax-error.test.ts"]
                        .contains(&event["file"]["path"].as_str().unwrap());
                    let errors: Vec<_> = event["errors"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|error| {
                            compiled.then(|| (&error["message"], &error["stack"][0]["line"]))
                        })
                        .collect();
                    results.insert(format!(
                        "{} {} {errors:?}",
                        event["file"]["path"], event["status"]
                    ));
                }
                "run_finished" => {
                    let errors = event["errors"].as_array().unwrap().iter();
                    results.extend(
                        errors.map(|it| format!("{} {}", it["path"], it["error"]["message"])),
                    );
                }
                "warning" => panic!("{engine}: {event}"),
                _ => {}
            }
        }
        (output.status.code(), results)
    };
    let (vitest, native) = (results(ENGINES[0]), results(ENGINES[1]));
    assert!(vitest.1.len() > 80, "{vitest:?}");
    let only = |a: &BTreeSet<String>, b: &BTreeSet<String>| {
        a.difference(b).cloned().collect::<Vec<_>>().join("\n")
    };
    assert_eq!(only(&vitest.1, &native.1), "", "only in Vitest");
    assert_eq!(only(&native.1, &vitest.1), "", "only in the native engine");
    assert_eq!(vitest.0, native.0);
}

/// Files run one after another in the same process, and each one leaves everything it can
/// changed.
#[test]
fn files_do_not_see_what_others_changed() {
    let output = milon("isolation", &["--engine=native", "mess"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let processes = text.lines().filter(|line| line.starts_with("PROCESS "));
    let processes: Vec<_> = processes.collect();
    assert_eq!(processes.len(), 3, "{text}");
    // In a process of its own, a file would find everything clean without any help.
    assert!(processes.iter().all(|it| *it == processes[0]), "{text}");

    for (fixture, args) in [
        ("isolation", &["--engine=native", "open"][..]),
        ("isolation-vitest", &["--engine=native"]),
    ] {
        let output = milon(fixture, args);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    }
}

/// The words between `start` and `end`, without quotes.
fn listed(path: &str, start: &str, end: &str) -> BTreeSet<String> {
    let text = std::fs::read_to_string(format!("{FIXTURES}../crates/{path}")).unwrap();
    let (_, rest) = text
        .split_once(start)
        .unwrap_or_else(|| panic!("{path}: {start}"));
    let (list, _) = rest.split_once(end).unwrap();
    let quoted = list.split(['\'', '"']).skip(1).step_by(2);
    quoted.map(str::to_owned).collect()
}

/// Rust and JavaScript each need these lists. A name in only one of them gives wrong results in
/// silence.
#[test]
fn lists_in_both_languages_are_the_same() {
    let own = listed("native/src/graph.rs", "const OWN: [&str; 5] = [", "];");
    assert_eq!(own, listed("native/src/config.mjs", "const OWN = [", "]"));
    let natives = std::fs::read_to_string(format!("{FIXTURES}../crates/native/src/worker.mjs"));
    let natives = natives.unwrap();
    let (_, natives) = natives.split_once("const natives = new Map([").unwrap();
    let (natives, _) = natives.split_once("\n])").unwrap();
    let names = natives.lines().filter_map(|line| line.split('\'').nth(1));
    assert_eq!(own, names.map(str::to_owned).collect());

    let printers = listed("native/src/reports.mjs", "const PRINTERS = [", "]");
    assert_eq!(
        printers,
        listed("cli/src/main.rs", "const PRINTERS: [&str; 11] = [", "]")
    );
    let clouds = listed("native/src/config.mjs", "const CLOUDS = [", "]");
    assert_eq!(
        clouds,
        listed("native/src/probe.rs", "const CLOUDS: [&str; 4] = [", "]")
    );
}

#[test]
fn native_engine_steps_aside_when_it_lacks_something() {
    let output = milon("blocker", &["--engine=native"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("because of onUnhandledError"));
}

/// Its worker mocks modules in another way, so results would be wrong.
#[test]
fn vitest_4_0_runs_in_its_own_engine() {
    let name = "tmp-vitest-4-0";
    let package = format!("{FIXTURES}{name}/node_modules/vitest");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        format!("{package}/package.json"),
        r#"{ "name": "vitest", "type": "module", "version": "4.0.18", "exports": { "./node": "./node.js", "./package.json": "./package.json" } }"#,
    )
    .unwrap();
    std::fs::write(
        format!("{package}/node.js"),
        "export const version = '4.0.18'\nexport const createVitest = () => { throw new Error('not real') }\n",
    )
    .unwrap();
    let output = milon(name, &["--engine=native"]);
    std::fs::remove_dir_all(format!("{FIXTURES}{name}")).unwrap();
    let errors = stderr(&output);
    assert!(errors.contains("because of Vitest 4.0.18"), "{errors}");
}

/// V8 refuses what another version compiled, and nothing would replace it.
#[test]
fn each_node_version_keeps_its_own_compiled_packages() {
    let cache = std::env::temp_dir().join(format!("milon-compiled-{}", std::process::id()));
    let compiled = || {
        let project = std::fs::read_dir(cache.join("milon/node_modules"))
            .unwrap()
            .next()
            .unwrap();
        std::fs::read_dir(project.unwrap().path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|it| it == "v8"))
            .expect("the run leaves the compiled packages")
    };
    let run = || {
        let output = command("basic")
            .args(["--engine=native", "pass"])
            .env("XDG_CACHE_HOME", &cache)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    };
    run();
    let node = Command::new("node").arg("--version").output().unwrap();
    let path = compiled();
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.contains(stdout(&node).trim()), "{name}");
    std::fs::write(&path, "written by something else").unwrap();
    run();
    let size = std::fs::metadata(&path).unwrap().len();
    std::fs::remove_dir_all(&cache).unwrap();
    assert!(size > 100, "{size}");
}

/// Node 24 does this by itself now and then, after it loaded Vite's native code.
#[test]
fn a_config_whose_process_never_exits_does_not_hang_milon() {
    let name = "tmp-endless-exit";
    let folder = format!("{FIXTURES}{name}");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        format!("{folder}/vitest.config.mjs"),
        "process.on('exit', () => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0))\nexport default {}\n",
    )
    .unwrap();
    std::fs::write(
        format!("{folder}/a.test.ts"),
        "import { it } from 'vitest'\nit('passes', () => {})\n",
    )
    .unwrap();
    let cache = std::env::temp_dir().join(format!("milon-exit-{}", std::process::id()));
    let mut child = command(name)
        .arg("--engine=native")
        .env("XDG_CACHE_HOME", &cache)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let status = loop {
        let status = child.try_wait().unwrap();
        if status.is_some() || started.elapsed() > Duration::from_secs(30) {
            break status;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = child.kill();
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(status.and_then(|status| status.code()), Some(0));
}

/// Also `test.provide` and `test.execArgv`.
#[test]
fn global_setup_reaches_the_tests() {
    for engine in ENGINES {
        let output = command("global-setup")
            .arg(engine)
            .env("DELETE_ME", "1")
            .output()
            .unwrap();
        let (text, errors) = (stdout(&output), stderr(&output));
        assert_eq!(output.status.code(), Some(0), "{engine} {text} {errors}");
        assert!(text.contains("Tests  5 passed"), "{engine} {text}");
        assert!(errors.contains("global teardown ran"), "{engine} {errors}");
        assert!(!errors.contains("own engine"), "{engine} {errors}");
    }
}

#[test]
fn failing_setup_stops_the_run() {
    for engine in ENGINES {
        let output = milon("failing-setup", &[engine]);
        let text = stdout(&output) + &stderr(&output);
        assert_eq!(output.status.code(), Some(1), "{engine} {text}");
        assert!(text.contains("setup broke"), "{engine} {text}");
    }
}

#[test]
fn a_teardown_that_never_ends_does_not_fail_the_run() {
    for engine in ENGINES {
        let output = milon("endless-teardown", &[engine]);
        let text = stdout(&output) + &stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
    }
}

#[test]
fn an_empty_run_passes_when_the_config_allows_it() {
    for engine in ENGINES {
        let output = milon("no-tests", &[engine]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {}",
            stderr(&output)
        );
        // The same project asks for reports. None must go missing in silence.
        let path = format!("{FIXTURES}no-tests/report.xml");
        let report = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(report.contains(r#"tests="0""#), "{engine} {report}");
        assert!(stderr(&output).contains("the json reporter"), "{engine}");
        assert!(!stderr(&output).contains("junit"), "{engine}");
    }
}

#[cfg(unix)]
#[test]
fn a_test_that_kills_its_process_fails_alone() {
    let output = milon("dying-worker", &["--engine=native"]);
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Files  1 failed, 1 passed"), "{text}");
    assert!(
        text.contains("process ended while this file was running"),
        "{text}"
    );
}

#[test]
fn failing_teardown_fails_the_run() {
    for engine in ENGINES {
        let output = milon("failing-teardown", &[engine]);
        let errors = stderr(&output);
        assert_eq!(output.status.code(), Some(1), "{engine} {errors}");
        assert!(errors.contains("teardown failed"), "{engine} {errors}");
    }
}

#[test]
fn a_plain_group_in_a_glob_finds_the_same_files() {
    let config = "export default { test: { include: ['src/**/(*.)+(spec|test).+(ts|js)'] } }";
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let files = [
        ("vitest.config.mjs", config),
        ("src/a.test.ts", test),
        ("src/x/b.c.spec.js", test),
        ("src/test.ts", test),
    ];
    for engine in ENGINES {
        let it = project(&format!("group{engine}"), &files);
        let text = stdout(&milon(&it.0, &[engine]));
        assert!(text.contains("Files  2 passed"), "{engine} {text}");
    }
}

#[test]
fn a_relative_jsx_import_source_starts_at_the_project_folder() {
    let config = if vite_major() >= 8 {
        "export default { oxc: { jsx: { runtime: 'automatic', importSource: './src/jsx' } } }"
    } else {
        "export default { esbuild: { jsx: 'automatic', jsxImportSource: './src/jsx' } }"
    };
    let runtime = "export const jsxDEV = tag => `<${tag}>`\n";
    let test = "import { expect, it } from 'vitest'\nit('x', () => expect(<b />).toBe('<b>'))\n";
    let files = [
        ("vitest.config.mjs", config),
        ("src/jsx/jsx-dev-runtime.js", runtime),
        ("src/deep/a.test.jsx", test),
    ];
    for engine in ENGINES {
        let it = project(&format!("source{engine}"), &files);
        let output = milon(&it.0, &[engine]);
        let text = stdout(&output) + &stderr(&output);
        assert!(text.contains("Files  1 passed"), "{engine} {text}");
    }
}

/// The jsdom environment of Vitest replaces `Request` and does not put it back.
#[test]
fn a_second_file_with_jsdom_has_a_working_request() {
    let config = "export default { test: { environment: 'jsdom', maxWorkers: 1 } }";
    let test = "import { expect, it } from 'vitest'\nit('x', () => expect({} instanceof Request).toBe(false))\n";
    let files = [
        ("vitest.config.mjs", config),
        ("a.test.js", test),
        ("b.test.js", test),
    ];
    for engine in ENGINES {
        let it = project(&format!("request{engine}"), &files);
        let text = stdout(&milon(&it.0, &[engine]));
        assert!(text.contains("Files  2 passed"), "{engine} {text}");
    }
}

#[test]
fn classic_jsx_uses_the_factory_of_the_project() {
    for engine in ENGINES {
        let output = milon("classic-jsx", &[engine]);
        let (text, errors) = (stdout(&output), stderr(&output));
        assert!(text.contains("Files  3 passed"), "{engine} {text}");
        assert_eq!(errors, "", "{engine}");
    }
}

#[test]
fn a_missed_coverage_threshold_fails_the_run() {
    for engine in ENGINES {
        let output = milon("coverage", &[engine]);
        let errors = stderr(&output);
        assert_eq!(output.status.code(), Some(1), "{engine} {errors}");
        assert!(
            errors.contains("does not meet global threshold"),
            "{engine} {errors}"
        );
        assert!(!errors.contains("warning"), "{engine} {errors}");
    }
}

#[test]
fn coverage_can_be_asked_for() {
    for engine in ENGINES {
        let output = milon("basic", &[engine, "--coverage", "pass"]);
        let (text, errors) = (stdout(&output), stderr(&output));
        assert_eq!(output.status.code(), Some(0), "{engine} {errors}");
        assert!(text.contains("% Stmts"), "{engine} {text}");
    }
}

#[test]
fn both_engines_measure_the_same_coverage() {
    // esbuild gives an enum another place, see `docs/gaps.md`.
    if vite_major() < 8 {
        return;
    }
    let [vitest, native] = ENGINES.map(|engine| {
        let folder = format!("{FIXTURES}coverage-cases/coverage/{engine}");
        let output = command("coverage-cases")
            .args([engine, "--coverage"])
            .env("REPORT", &folder)
            .output()
            .unwrap();
        let errors = stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {errors}");
        assert_eq!(errors, "", "{engine}");
        let report = std::fs::read(format!("{folder}/coverage-final.json")).unwrap();
        serde_json::from_slice::<Value>(&report).unwrap()
    });
    assert_eq!(counts(&vitest), counts(&native));
    assert!(counts(&native).iter().any(|it| it.contains("no-test.ts")));
}

/// Where everything in a coverage report starts and how often it ran. Where it ends can differ,
/// because the two compilers do not map the same positions.
fn counts(report: &Value) -> BTreeSet<String> {
    let mut counts = BTreeSet::new();
    for (path, file) in report.as_object().unwrap() {
        for (kind, places) in [("s", "statementMap"), ("f", "fnMap"), ("b", "branchMap")] {
            for (id, place) in file[places].as_object().unwrap() {
                let start = [&place["start"], &place["loc"]["start"]];
                let start = start.into_iter().find(|it| !it.is_null()).unwrap();
                let (line, column) = (&start["line"], &start["column"]);
                let count = &file[kind][id];
                counts.insert(format!("{path} {kind} {line}:{column} {count}"));
            }
        }
    }
    counts
}

/// The report breaks after the tests, and what `globalSetup` started still has to stop.
#[test]
fn a_broken_coverage_report_fails_the_run_and_keeps_the_teardown() {
    let output = milon("coverage-broken", &[]);
    let (text, errors) = (stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(1), "{text} {errors}");
    assert!(text.contains("no-such-reporter"), "{text}");
    assert!(text.contains("teardown ran"), "{text}");
    assert_eq!(coverage_locks("coverage-broken"), Vec::<String>::new());
}

#[test]
fn coverage_with_istanbul_runs_in_vitest() {
    let errors = stderr(&milon("coverage-istanbul", &[]));
    assert!(errors.contains("coverage with istanbul"), "{errors}");
}

#[test]
fn dead_engine_does_not_hang_milon() {
    let started = Instant::now();
    // No pipes: on Windows the leaked process inherits them, and reading them to the end
    // would measure how long that process lives instead of milon.
    let status = command("leaked-process")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[cfg(unix)]
#[test]
fn ctrl_c_ends_a_stuck_teardown() {
    use std::io::{BufRead, BufReader};

    // milon waits for a reader of this pipe between the summary and the teardown, which is
    // where it once lost a Ctrl-C.
    let report = std::env::temp_dir().join(format!("milon-pipe-{}", std::process::id()));
    let _ = std::fs::remove_file(&report);
    let made = Command::new("mkfifo").arg(&report).status().unwrap();
    assert!(made.success());

    let mut child = command("stuck-teardown")
        .arg("--junit")
        .arg(&report)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // The summary is the last thing printed before the teardown.
    assert!(
        lines
            .map_while(Result::ok)
            .any(|line| line.starts_with("Time"))
    );

    let started = Instant::now();
    let interrupted = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(interrupted.success());
    std::fs::read(&report).unwrap();
    std::fs::remove_file(&report).unwrap();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(5) {
            // Not `kill`, which gives milon no chance to end its workers.
            let id = child.id().to_string();
            Command::new("kill").args(["-TERM", &id]).status().unwrap();
            panic!("milon did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(130));
}

#[test]
fn update_writes_snapshots() {
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let name = format!("update-{index}");
        let folder = format!("{FIXTURES}{name}");
        std::fs::create_dir_all(format!("{folder}/__snapshots__")).unwrap();
        std::fs::write(
            format!("{folder}/old.test.ts"),
            "import { expect, it } from 'vitest'\nit('a', () => expect(1).toMatchSnapshot())\nit('b', () => { expect(2).toMatchInlineSnapshot(`3`) })\n",
        )
        .unwrap();
        std::fs::write(
            format!("{folder}/__snapshots__/old.test.ts.snap"),
            "// Vitest Snapshot v1, https://vitest.dev/guide/snapshot.html\n\nexports[`a 1`] = `9`;\n",
        )
        .unwrap();
        let codes = [&[engine][..], &[engine, "-u"], &[engine]]
            .map(|args| milon(&name, args).status.code());
        let test = std::fs::read_to_string(format!("{folder}/old.test.ts")).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(codes, [Some(1), Some(0), Some(0)], "{engine}");
        assert!(
            test.contains("toMatchInlineSnapshot(`2`)"),
            "{engine} {test}"
        );
    }
}

/// A project that lives as long as its test, without the files of [`Repository::new`].
fn project(name: &str, files: &[(&str, &str)]) -> Repository {
    let it = Repository(format!("tmp-{name}"));
    let _ = std::fs::remove_dir_all(it.path(""));
    for (file, text) in files {
        it.write(file, text);
    }
    it
}

/// Files that write their name when they run.
fn traces(names: &[&str]) -> Vec<(String, String)> {
    let test = |name: &&str| {
        let text = format!(
            "import {{ appendFileSync }} from 'node:fs'\nimport {{ it }} from 'vitest'\nit('x', async () => {{\n  await new Promise(done => setTimeout(done, 50))\n  appendFileSync('order.txt', '{name} ')\n}})\n"
        );
        (format!("{name}.test.ts"), text)
    };
    names.iter().map(test).collect()
}

fn order_of(name: &str, config: &str, tests: &[&str]) -> Vec<String> {
    let run = |engine: &&str| {
        let traces = traces(tests);
        let mut files: Vec<_> = traces.iter().map(|(a, b)| (&**a, &**b)).collect();
        files.push(("vitest.config.mjs", config));
        let it = project(&format!("{name}{engine}"), &files);
        let output = milon(&it.0, &[engine]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
        // Falling back would give the right order too.
        let said = stderr(&output);
        if name == "shuffle" && vitest_version() >= (5, 2) {
            let falls_back = said.contains("the random order of Vitest 5.2");
            assert_eq!(falls_back, *engine == "--engine=native", "{said}");
        } else {
            assert_eq!(said, "");
        }
        std::fs::read_to_string(it.path("order.txt")).unwrap()
    };
    ENGINES.iter().map(run).collect()
}

#[test]
fn a_seed_gives_the_order_of_vitest() {
    let config = "export default { test: { maxWorkers: 1, sequence: { shuffle: { files: true }, seed: 7 } } }";
    let orders = order_of("shuffle", config, &["a", "b", "c", "d", "e", "f"]);
    assert_eq!(orders[0], orders[1]);
    assert_ne!(orders[0], "a b c d e f ");
}

#[test]
fn groups_run_one_after_another() {
    let config = "const project = (name, groupOrder) => ({ test: { name, include: [`${name}*.test.ts`], sequence: { groupOrder } } })
export default { test: { projects: [project('a', 2), project('b', 1)] } }";
    for order in order_of("groups", config, &["a", "b"]) {
        assert_eq!(order, "b a ");
    }
}

/// Vitest runs these last, and one at a time.
#[test]
fn a_project_with_one_worker_does_not_slow_the_others() {
    let config = "const project = (name, more) => ({ test: { name, include: [`${name}*.test.ts`], ...more } })
export default { test: { projects: [project('a', { maxWorkers: 1 }), project('b', {})] } }";
    for order in order_of("workers", config, &["a1", "a2", "b1", "b2"]) {
        let (first, last) = order.split_at(6);
        assert!(!first.contains('a') && !last.contains('b'), "{order}");
    }
}

#[test]
fn threads_behave_like_threads() {
    let it = project(
        "threads",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { pool: 'threads' } }",
            ),
            (
                "a.test.ts",
                "import { isMainThread } from 'node:worker_threads'
import { expect, it } from 'vitest'
it('is no main thread', () => expect(isMainThread).toBe(false))
it('cannot change the folder', () => expect(() => process.chdir('/')).toThrow())
",
            ),
        ],
    );
    let output = milon(&it.0, &["--engine=native"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert_eq!(stderr(&output), "");
}

const PRINTS: &str = "import { it } from 'vitest'
it('passes', () => console.log('from a pass'))
it('hides', () => console.log('secret'))
it('fails', () => {
  console.log('from a failure')
  throw new Error('x')
})
";

#[test]
fn the_config_decides_which_logs_show_up() {
    let config = "export default { test: { onConsoleLog: text => !text.includes('secret') } }";
    for engine in ENGINES {
        let it = project(
            &format!("logs{engine}"),
            &[("vitest.config.mjs", config), ("a.test.ts", PRINTS)],
        );
        let shown = |args: &[&str]| {
            let output = milon(&it.0, &[&[engine], args].concat());
            assert_eq!(stderr(&output), "", "{engine}");
            let text = stdout(&output);
            ["from a pass", "secret", "from a failure"].map(|log| text.contains(log))
        };
        assert_eq!(shown(&[]), [true, false, true], "{engine}");
        assert_eq!(shown(&["--silent"]), [false, false, false], "{engine}");
        let failed = shown(&["--silent=passed-only"]);
        assert_eq!(failed, [false, false, true], "{engine}");
    }
}

/// Everything about a run that is not a plain pass or failure.
#[test]
fn details_of_a_run_are_the_same_in_both_engines() {
    let files = [
        (
            "vitest.config.mjs",
            "export default { test: { detectAsyncLeaks: true, includeSource: ['src/*.ts'], tags: [{ name: 'db' }] } }",
        ),
        ("src/plain.ts", "export const two = 2\n"),
        (
            "src/add.ts",
            "export const add = (a: number, b: number) => a + b
if (import.meta.vitest) {
  const { expect, it } = import.meta.vitest
  it('adds', () => expect(add(1, 2)).toBe(3))
}
",
        ),
        (
            "a.test.ts",
            "import { expect, it } from 'vitest'
it.todo('later')
it.fails('is broken', () => expect(1).toBe(2))
it('skips', ({ skip }) => skip('no database'))
it('says', async ({ annotate }) => void (await annotate('look here', 'warning')))
it('leaks', { tags: ['db'] }, () => void setInterval(() => {}, 1000))
it('keeps', () => expect('y').toMatchSnapshot())
",
        ),
        (
            "__snapshots__/a.test.ts.snap",
            "// Vitest Snapshot v1, https://vitest.dev/guide/snapshot.html\n\nexports[`gone 1`] = `\"x\"`;\n\nexports[`keeps 1`] = `\"y\"`;\n",
        ),
    ];
    let runs = ENGINES.map(|engine| {
        let it = project(&format!("details{engine}"), &files);
        // In a CI, an obsolete snapshot fails the run.
        let milon = |name: &str, args: &[&str]| {
            let mut command = command(name);
            command.env_remove("CI").env_remove("GITHUB_ACTIONS");
            command.args(args).output().unwrap()
        };
        let output = milon(&it.0, &[engine, "--json"]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
        let mut said = BTreeSet::new();
        for line in stdout(&output).lines() {
            let mut event: Value = serde_json::from_str(line).unwrap();
            match event["type"].as_str().unwrap() {
                "test_finished" => {
                    event["test"]["duration_ms"] = Value::Null;
                    said.insert(event.to_string());
                }
                "file_finished" => {
                    said.insert(format!("{} {}", event["file"], event["obsolete"]));
                }
                "warning" => {
                    said.insert(event.to_string());
                }
                _ => {}
            }
        }
        let text = stdout(&milon(&it.0, &[engine]));
        let line = milon(&it.0, &[engine, "a.test.ts:5"]);
        let tags = milon(&it.0, &[engine, "--tags-filter=db", "a.test"]);
        for part in [
            "4 passed, 1 expected failure, 1 skipped, 1 todo",
            "1 obsolete",
            "a.test.ts > gone 1",
        ] {
            assert!(text.contains(part), "{engine} {text}");
        }
        for output in [line, tags] {
            let text = stdout(&output);
            assert!(text.contains("Tests  1 passed"), "{engine} {text}");
        }
        said
    });
    assert!(
        runs[0].iter().any(|it| it.contains("Timeout leaking")),
        "{runs:?}"
    );
    assert_eq!(runs[0], runs[1]);
}

#[test]
fn options_win_over_the_config() {
    for engine in ENGINES {
        let it = project(
            &format!("options{engine}"),
            &[
                (
                    "other.config.mjs",
                    "export default { test: { projects: ['a', 'b'].map(name => ({ test: { name, include: [`${name}*.test.ts`] } })) } }",
                ),
                (
                    "a1.test.ts",
                    "import { it } from 'vitest'\nlet runs = 0\nit('x', () => { if (runs++ < 1) throw new Error('x') })\n",
                ),
                ("a2.test.ts", "throw new Error('left out')\n"),
                ("b.test.ts", "throw new Error('left out')\n"),
            ],
        );
        let options = ["--config=other.config.mjs", "--project=a"];
        let more = ["--exclude=a2*", "--retry=1", engine];
        let (code, files, said) = it.run(&[options.as_slice(), &more].concat());
        assert_eq!(
            (code, files),
            (Some(0), vec!["a1.test.ts".into()]),
            "{said}"
        );
        let nothing = [options.as_slice(), &["nope", "--pass-with-no-tests"]].concat();
        assert_eq!(it.run(&nothing).0, Some(0), "{engine}");
    }
}

/// Mocks move above the imports, so Vitest refuses the places where that would surprise.
#[test]
fn mocks_in_a_wrong_place_fail_as_in_vitest() {
    let plugin = "export default { plugins: [{ name: 'own', transform: (code, id) => (id.endsWith('.ts') ? `${code}\n/* own */` : undefined) }] }";
    let cases = [
        ("nested", "it('y', () => { vi.mock('./b'); vi.unmock('./c') })"),
        ("block", "{ vi.mock('./b') }"),
        ("hook", "beforeAll(() => { vi.hoisted(() => 1) })"),
        ("awaited", "await vi.mock('./b')"),
        ("constant", "const m = vi.mock('./b')"),
        ("exported", "export const m = vi.hoisted(() => 1)"),
        ("default", "export default await vi.hoisted(async () => 1)"),
        ("inside", "vi.hoisted(() => { vi.mock('./b') })"),
        ("other-name", "import { vi as other } from 'vitest'\nimport { b } from './b'\nother.mock('./b', () => ({ b: 5 }))\nif (b === 5) throw new Error('moved')"),
        ("namespace", "import * as vitest from 'vitest'\nimport { b } from './b'\nvitest.vi.mock('./b', () => ({ b: 5 }))\nif (b === 5) throw new Error('moved')"),
        ("right", "const m = vi.hoisted(() => 5)\nvi.mock('./b', () => ({ b: m }))\nimport { b } from './b'\nit('y', () => { if (b !== 5) throw b })"),
    ]
    .map(|(name, code)| {
        let start = "import { beforeAll, it, vi } from 'vitest'\n";
        (format!("{name}.test.ts"), format!("{start}{code}\nit('x', () => {{}})\n"))
    });
    for (index, config) in ["export default {}", plugin].iter().enumerate() {
        let mut files: Vec<_> = cases.iter().map(|(a, b)| (&**a, &**b)).collect();
        files.extend([
            ("vitest.config.mjs", *config),
            ("b.ts", "export const b = 1\n"),
        ]);
        let it = project(&format!("misplaced{index}"), &files);
        let [ours, vitest] = ENGINES.map(|engine| {
            let output = milon(&it.0, &[engine, "--json"]);
            let mut said: Vec<_> = stdout(&output)
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|event| event["type"] == "file_finished")
                .map(|it| {
                    let error = &it["errors"][0];
                    let parts = [
                        &it["file"]["path"],
                        &it["status"],
                        &error["name"],
                        &error["message"],
                    ];
                    parts.map(ToString::to_string).join(" ")
                })
                .collect();
            said.sort();
            said
        });
        assert_eq!(ours, vitest);
        // Vitest 4 only warns about the ones that are not at the top level.
        let wrong = if vitest_major() < 5 { 3 } else { 8 };
        assert_eq!(
            ours.iter().filter(|it| it.contains("failed")).count(),
            wrong
        );
    }
}

#[test]
fn what_vite_compiles_reads_the_environment_of_the_test() {
    let it = project(
        "vite-env",
        &[
            (
                "vitest.config.mjs",
                "export default { plugins: [{ name: 'own', transform: () => undefined }] }\n",
            ),
            (
                "b.ts",
                "#!/usr/bin/env node\nexport const env = () => process.env\n",
            ),
            (
                "a.test.ts",
                "import { expect, it, vi } from 'vitest'
import { env } from './b'
it('x', () => {
  vi.stubEnv('FOO', 'x')
  process.env.BAR = 'y'
  import.meta.env.VITE_OWN = 'z'
  const { FOO, BAR, MODE, DEV } = import.meta.env
  expect([FOO, BAR, env().VITE_OWN, MODE, DEV]).toEqual(['x', 'y', 'z', 'test', true])
})
",
            ),
        ],
    );
    for engine in ENGINES {
        let output = milon(&it.0, &[engine]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    }
}

/// The root runs its setup once, and nothing else runs the one of a config that projects share.
#[test]
fn projects_run_the_setup_of_the_config_that_they_extend() {
    let setup = |name: &str| {
        format!(
            "import {{ appendFileSync }} from 'node:fs'
export default project => {{
  appendFileSync('order.txt', `+{name}:${{project.name}}:${{project.config.mode}}:${{project.config.watch}} `)
  return () => appendFileSync('order.txt', `-{name}:${{project.name}} `)
}}
"
        )
    };
    let (root, shared) = (setup("root"), setup("shared"));
    let config = "export default { test: { globalSetup: './root.ts', projects: [
  { extends: true, test: { name: 'a' } },
  { extends: './shared.config.mjs', test: { name: 'b' } },
] } }";
    let orders = ENGINES.map(|engine| {
        let it = project(
            "shared-setup",
            &[
                ("vitest.config.mjs", config),
                (
                    "shared.config.mjs",
                    "export default { test: { globalSetup: './shared.ts' } }",
                ),
                ("root.ts", &root),
                ("shared.ts", &shared),
                (
                    "a.test.ts",
                    "import { it } from 'vitest'\nit('x', () => {})\n",
                ),
            ],
        );
        let output = milon(&it.0, &[engine]);
        assert_eq!(stderr(&output), "");
        std::fs::read_to_string(it.path("order.txt")).unwrap()
    });
    assert_eq!(orders[0], orders[1]);
    // Each setup and its end. In Vitest 4, `extends: true` runs the one of the root once more.
    let steps = if vitest_major() < 5 { 6 } else { 4 };
    assert_eq!(orders[0].split_whitespace().count(), steps, "{}", orders[0]);
}

#[test]
fn a_setup_that_needs_more_than_milon_has_runs_in_vitest() {
    for (index, setup) in [
        "export default project => { project.config.testTimeout = 4000 }",
        "export default project => { project.config.sequence.hooks = 'list' }",
        "export default project => { if (!project.config.api) throw new Error('no api') }",
        "export default project => { ({ ...project.config }) }",
        "export default project => project.vitest.projects[0].provide('a', 1)",
    ]
    .iter()
    .enumerate()
    {
        let it = project(
            &format!("setup-unfit-{index}"),
            &[
                (
                    "vitest.config.mjs",
                    "export default { test: { globalSetup: './setup.ts' } }",
                ),
                ("setup.ts", setup),
                (
                    "a.test.ts",
                    "import { it } from 'vitest'\nit('x', () => {})\n",
                ),
            ],
        );
        let output = milon(&it.0, &[]);
        assert_eq!(output.status.code(), Some(0), "{setup} {}", stderr(&output));
        // The last one has all that it needs.
        assert_eq!(
            stderr(&output).contains("a globalSetup that"),
            index < 4,
            "{setup} {}",
            stderr(&output)
        );
    }
}

/// Node.js loads `late` by itself, because its name is only known while the test runs.
#[test]
fn a_package_that_node_loads_can_import_one_that_milon_has() {
    let it = project(
        "late-package",
        &[
            ("vitest.config.mjs", "export default {}\n"),
            (
                "node_modules/tool/index.js",
                "module.exports = () => 'tool'\n",
            ),
            (
                "node_modules/late/package.json",
                r#"{ "type": "module", "exports": "./index.js" }"#,
            ),
            (
                "node_modules/late/index.js",
                "import tool from 'tool'\nexport default tool()\n",
            ),
            (
                "node_modules/entry/package.json",
                r#"{ "type": "module", "exports": "./index.js" }"#,
            ),
            (
                "node_modules/entry/index.js",
                "export const get = name => import(name)\nexport const tool = () => import('tool')\n",
            ),
            (
                "a.test.ts",
                "import { get, tool } from 'entry'
import { expect, it } from 'vitest'
it('x', async () => {
  expect((await get('late')).default).toBe('tool')
  expect((await tool()).default()).toBe('tool')
})
",
            ),
        ],
    );
    for engine in ENGINES {
        let output = milon(&it.0, &[engine]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    }
}

/// All code of Vitest is broken here, so nothing of milon can use it.
#[test]
fn projects_run_without_the_code_of_vitest() {
    let config = "export default {
  plugins: [{ name: 'own', transform: (code, id) => (id.endsWith('/b.ts') ? code.replace('ONE', '1') : undefined) }],
  test: {
    globalSetup: 'setup.ts',
    onConsoleLog: text => !text.includes('hidden'),
    coverage: { enabled: true, include: ['b.ts'], reporter: 'json-summary' },
    projects: [
      { extends: true, test: { name: 'node' } },
      { extends: true, test: { name: 'dom', environment: 'jsdom', env: { DOM: 'yes' } } },
    ],
  },
}
";
    let test = "import { expect, inject, it, vi } from 'vitest'
import { b, twice } from './b'
vi.mock(import('./b'), async original => ({ ...(await original()), b: 5 }))
it('x', () => {
  console.log('hidden')
  console.error('shown')
  expect([b, twice(vi.fn(() => 2)), inject('port')]).toEqual([5, 4, 80])
  expect(typeof document).toBe(process.env.DOM ? 'object' : 'undefined')
  expect({ b }).toMatchInlineSnapshot(`
    {
      \"b\": 5,
    }
  `)
})
";
    let it = project(
        "broken-vitest",
        &[
            ("vitest.config.mjs", config),
            (
                "setup.ts",
                "export default ({ provide }) => provide('port', 80)\n",
            ),
            (
                "b.ts",
                "export const b: number = ONE\nexport const twice = (it: () => number) => it() * 2\n",
            ),
            ("a.test.ts", test),
        ],
    );
    for name in ["vitest", "@vitest"] {
        let to = it.path(&format!("node_modules/{name}"));
        copy(format!("{FIXTURES}node_modules/{name}"), &to);
    }
    // The libraries of Istanbul have a copy with this name.
    for name in [
        "vitest",
        "@vitest/coverage-v8",
        "@vitest/mocker",
        "@vitest/spy",
    ] {
        break_code(it.path(&format!("node_modules/{name}")).as_ref());
    }
    let output = milon(&it.0, &["--engine=native", "--json"]);
    let text = stdout(&output);
    assert_eq!(stderr(&output), "");
    assert_eq!(text.matches(r#""status":"passed""#).count(), 4, "{text}");
    assert!(text.contains("shown") && !text.contains("hidden"), "{text}");
    let report = std::fs::read_to_string(it.path("coverage/coverage-summary.json")).unwrap();
    let report: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["total"]["lines"]["pct"], 100, "{report}");
}

/// Vitest 4 and 5 differ in all of these, so the CI has to run it with both.
#[test]
fn rules_of_the_installed_vitest_are_kept() {
    let test = "import * as module from 'estree-walker'
import * as script from 'picomatch'
import { beforeEach, describe, expect, it, vi } from 'vitest'
let running = 0
const alone = async () => {
  running += 1
  await new Promise(done => setTimeout(done, 20))
  const most = running
  await new Promise(done => setTimeout(done, 20))
  running -= 1
  expect(most).toBe(1)
}
describe.concurrent('test', () => {
  it('a', { sequential: true } as any, alone)
  it('b', { sequential: true } as any, alone)
})
describe.concurrent('suite', () => {
  describe('in', { sequential: true } as any, () => { it('a', alone); it('b', alone) })
})
describe('', () => { it('no name', () => {}) })
it('empty text', () => expect(() => { throw new Error('boom') }).toThrow(''))
it('late poll', () => expect.poll(() => new Promise(done => setTimeout(done, 90, 1)), { timeout: 30 }).toBe(1))
it('not awaited', () => { expect(Promise.resolve(1)).resolves.toBe(1) })
it('class', () => { const Dog = vi.fn(class { bark() {} }); expect(new Dog().bark).toBeTypeOf('function') })
it('returned', () => { expect(vi.fn()).returned })
it('spy on a module', () => { vi.spyOn(module, 'walk') })
it('spy on a script', () => { vi.spyOn(script, 'scan') })
describe('hook', () => {
  let ready = false
  it('late', () => { beforeEach(() => { ready = true }) })
  it('ready', () => expect(ready).toBe(true))
})
it('hook in a hook', ({ onTestFinished }) => onTestFinished(it => it.onTestFinished(() => {})))
const tries = [0, 0, 0]
it.fails('fails, retry', { retry: 1 }, () => expect(++tries[0]).toBe(2))
it.fails('fails, repeats', { repeats: 2 }, () => expect(++tries[1]).toBe(2))
it('repeats, retry', { repeats: 1, retry: 1 }, () => expect(++tries[2]).toBeGreaterThan(2))
it('not faked', () => {
  vi.useFakeTimers({ toNotFake: ['Date'] })
  const start = Date.now()
  vi.advanceTimersByTime(60_000)
  vi.useRealTimers()
  expect(Date.now() - start).toBeLessThan(60_000)
})
";
    let it = project("rules", &[("a.test.ts", test)]);
    let runs = ENGINES.map(|engine| {
        ["", "^ no", "^no", "test > a", "test a"].map(|name| {
            let mut args = vec![engine, "--json"];
            if !name.is_empty() {
                args.extend(["-t", name]);
            }
            let mut results: Vec<_> = stdout(&milon(&it.0, &args))
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|event| event["type"] == "test_finished")
                .map(|it| format!("{} {}", it["test"]["path"], it["test"]["status"]))
                .collect();
            results.sort();
            results
        })
    });
    assert_eq!(runs[0][0].len(), 19);
    assert_eq!(runs[0], runs[1]);
}

/// While its process is busy, Vitest reports the end of a file before the tests in it.
#[test]
fn a_busy_vitest_does_not_repeat_results() {
    let config = "const busy = () => {
  const end = performance.now() + 300
  while (performance.now() < end);
}
const configureVitest = ({ vitest }) => {
  const add = vitest.snapshot.add
  vitest.snapshot.add = function (...args) {
    busy()
    setImmediate(busy)
    return add.apply(this, args)
  }
}
export default { plugins: [{ name: 'busy', configureVitest }] }";
    let test = "import { expect, it } from 'vitest'
for (let i = 0; i < 9; i++) {
  it(`passes ${i}`, () => {})
  it(`fails ${i}`, () => expect(1).toBe(2))
  it.skip(`skipped ${i}`, () => {})
}
";
    let it = project(
        "busy",
        &[("vitest.config.mjs", config), ("a.test.ts", test)],
    );
    let text = stdout(&milon(&it.0, &["--engine=vitest"]));
    assert!(text.contains("a.test.ts 27 tests, 9 skipped"), "{text}");
    assert!(text.contains("9 failed, 9 passed, 9 skipped"), "{text}");
}

/// Vitest 4 reads it, and Vitest 5 does not.
#[test]
fn a_new_config_in_a_folder_above_is_noticed() {
    let it = project(
        "above",
        &[
            ("sub/package.json", "{}"),
            (
                "sub/a.test.ts",
                "import { expect, it } from 'vitest'\nit('x', () => expect(process.env.STRICT).toBeUndefined())\n",
            ),
        ],
    );
    let folder = format!("{}/sub", it.0);
    let run = |engine| {
        let mut command = command(&folder);
        command.arg(engine).env_remove("CI");
        command.env("XDG_CACHE_HOME", it.path("cache"));
        command.output().unwrap().status.code()
    };
    assert_eq!(run("--engine=native"), Some(0));
    let config = "export default { test: { env: { STRICT: '1' } } }";
    std::fs::write(it.path("vitest.config.mjs"), config).unwrap();
    let codes = ENGINES.map(run);
    assert_eq!(codes[0], codes[1]);
    assert_eq!(codes[0], Some(i32::from(vitest_major() < 5)));
}

#[test]
fn a_variable_with_an_own_prefix_is_never_an_old_one() {
    let it = project(
        "prefix",
        &[
            (
                "vitest.config.mjs",
                "export default { envPrefix: 'APP_' }\n",
            ),
            (
                "a.test.ts",
                "import { expect, it } from 'vitest'\nit('x', () => expect((import.meta as any).env.APP_X).toBe('one'))\n",
            ),
        ],
    );
    let codes = ["one", "two"].map(|value| {
        let mut command = command(&it.0);
        command.arg("--engine=native").env_remove("CI");
        command.env("APP_X", value);
        command.env("XDG_CACHE_HOME", it.path("cache"));
        command.output().unwrap().status.code()
    });
    assert_eq!(codes, [Some(0), Some(1)]);
}

/// Nothing knows which snapshots such a file still uses.
#[test]
fn an_update_keeps_the_snapshots_of_a_file_that_does_not_load() {
    let test = "import { expect, it } from 'vitest'\nimport './none'\nit('a', () => expect(1).toMatchSnapshot())\n";
    let saved = "// Vitest Snapshot v1, https://vitest.dev/guide/snapshot.html\n\nexports[`a 1`] = `1`;\n\nexports[`b 1`] = `1`;\n";
    let file = "__snapshots__/a.test.ts.snap";
    for engine in ENGINES {
        let it = project(
            &format!("unloaded{engine}"),
            &[("a.test.ts", test), (file, saved)],
        );
        let output = milon(&it.0, &[engine, "-u"]);
        assert_eq!(output.status.code(), Some(1), "{engine}");
        let now = std::fs::read_to_string(it.path(file)).unwrap();
        assert_eq!(now, saved, "{engine}");
    }
}

#[test]
fn a_snapshot_in_a_test_that_has_to_fail_is_a_mistake() {
    let test = "import { it } from 'vitest'\nit.fails('x', ({ expect }) => { expect(1).toMatchSnapshot() })\n";
    for engine in ENGINES {
        let it = project(&format!("must-fail{engine}"), &[("a.test.ts", test)]);
        // Without `-u`, Vitest 4 writes no snapshot in a CI, and then the test does fail.
        let output = milon(&it.0, &[engine, "-u"]);
        assert_eq!(output.status.code(), Some(1), "{engine}");
    }
}

/// For Vitest any text in `CI` means a CI, where a new snapshot is a mistake.
#[test]
fn a_ci_that_is_false_is_still_a_ci() {
    let test = "import { expect, it } from 'vitest'\nit('x', () => expect(1).toMatchSnapshot())\n";
    for engine in ENGINES {
        let it = project(&format!("ci-false{engine}"), &[("a.test.ts", test)]);
        let output = command(&it.0)
            .arg(engine)
            .env("CI", "false")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{engine}");
    }
}

#[test]
fn projects_follow_the_root_config() {
    let test = |body: &str| {
        format!("import {{ expect, it }} from 'vitest'\nit('x', async () => {{ {body} }})\n")
    };
    let late = "Promise.reject(new Error('late')); await new Promise(done => setTimeout(done, 20))";
    let config = |root: &str, a: &str| {
        format!(
            "export default {{ test: {{ {root} env: {{ FROM: 'root' }}, projects: [
  {{ test: {{ name: 'a', include: ['a.test.ts'], {a} }} }},
  {{ test: {{ name: 'b', include: ['b.test.ts'] }} }},
] }} }}\n"
        )
    };
    let it = project(
        "root-rules",
        &[
            ("a.test.ts", &test("expect(process.env.FROM).toBe('root')")),
            ("b.test.ts", &test(late)),
        ],
    );
    let ignore = "dangerouslyIgnoreUnhandledErrors: true,";
    for (root, a, expected) in [("", ignore, Some(1)), (ignore, "", Some(0))] {
        std::fs::write(it.path("vitest.config.mjs"), config(root, a)).unwrap();
        let codes = ENGINES.map(|engine| milon(&it.0, &[engine]).status.code());
        assert_eq!(codes, [expected; 2], "{root}{a}");
    }
    // Vitest 4 runs a project that fits one of the two.
    let not_both = ["--project", "!a", "--project", "!b"];
    let codes = ENGINES.map(|engine| {
        let args = [&[engine], &not_both[..]].concat();
        milon(&it.0, &args).status.success()
    });
    assert_eq!(codes, [vitest_major() < 5; 2]);
}

/// Vite reads the config and compiles, and milon does the rest.
#[test]
fn a_project_without_vitest_runs() {
    let folder = std::env::temp_dir().join(format!("milon-alone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("node_modules")).unwrap();
    for (name, text) in [
        ("package.json", "{ \"type\": \"module\" }"),
        (
            "vitest.config.ts",
            "import { configDefaults, defineConfig } from 'vitest/config'
export default defineConfig({
  test: { globalSetup: './setup.ts', exclude: [...configDefaults.exclude, 'left-out.test.ts'] },
})
",
        ),
        (
            "setup.ts",
            "export default ({ provide }: any) => provide('port', 80)\n",
        ),
        ("left-out.test.ts", "throw new Error('excluded')\n"),
        (
            "a.test.ts",
            "import { expect, inject, it, vi } from 'vitest'
it('x', () => {
  const mock = vi.fn(() => inject('port'))
  expect(mock()).toBe(80)
  expect(mock.mock.calls).toMatchInlineSnapshot(`
    [
      [],
    ]
  `)
})
",
        ),
    ] {
        std::fs::write(folder.join(name), text).unwrap();
    }
    // A junction, because links need a permission on Windows.
    let link = "fs.symlinkSync(fs.realpathSync(process.argv[1]), process.argv[2], 'junction')";
    let linked = Command::new("node")
        .args(["-e", link, &format!("{FIXTURES}node_modules/vite")])
        .arg(folder.join("node_modules/vite"))
        .status();
    assert!(linked.unwrap().success());
    let run = |engine: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_milon"));
        command.args(["run", engine]).current_dir(&folder);
        command.env("XDG_CACHE_HOME", folder.join("cache"));
        command.output().unwrap()
    };
    let (ours, vitest) = (run("--engine=native"), run("--engine=vitest"));
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(stderr(&ours), "");
    assert!(
        stdout(&ours).contains("Tests  1 passed"),
        "{}",
        stdout(&ours)
    );
    assert!(stderr(&vitest).contains("Vitest is not installed"));
}

fn break_code(folder: &std::path::Path) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            break_code(&path);
        } else if path.extension().is_some_and(|it| it == "js" || it == "mjs") {
            std::fs::write(path, "throw new Error('code of Vitest')").unwrap();
        }
    }
}

fn copy(from: impl AsRef<std::path::Path>, to: impl AsRef<std::path::Path>) {
    std::fs::create_dir_all(&to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let from = entry.unwrap().path();
        let to = to.as_ref().join(from.file_name().unwrap());
        if from.is_dir() {
            copy(&from, &to);
        } else {
            std::fs::copy(from, to).unwrap();
        }
    }
}

/// Scripts that call Vitest have to work after only the name of the command changes.
#[test]
fn flags_of_vitest_scripts_work() {
    let output = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_milon"))
            .args(args)
            .output()
            .unwrap();
        (
            output.status.code(),
            stdout(&output) + "\n" + &stderr(&output),
        )
    };
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let it = Repository::new(&format!("vitest-flags-{index}"));
        it.write(
            "vitest.config.mjs",
            "export default { test: { reporters: ['html'] } }\n",
        );
        it.write(
            "env.test.ts",
            "import { expect, it } from 'vitest'\nit('has a page', () => expect(typeof document).toBe('object'))\nit('fails', () => expect(1).toBe(2))\n",
        );
        let root = it.path("");
        let start = ["--root", &root, "run", engine, "--run", "--watch=false"];
        let page = ["env.test", "--environment", "jsdom"];
        let named = ["--testNamePattern=has a", "--reporter=verbose"];
        let (code, text) = output(&[&start[..], &page, &named].concat());
        assert_eq!(code, Some(0), "{engine} {text}");
        assert!(!text.contains("reporter"), "{engine} {text}");

        let report = it.path("report.xml");
        let junit = ["--reporter=junit", "--outputFile", &report];
        let (code, text) = output(&[&start[..], &page, &junit].concat());
        assert_eq!(code, Some(1), "{engine} {text}");
        let report = std::fs::read_to_string(&report).unwrap();
        assert!(report.contains("has a page"), "{engine} {report}");

        it.write("src/a.ts", "export const a = 1\nexport const c = () => 2\n");
        let coverage = [
            "a.test",
            "--coverage.enabled",
            "--coverage.reporter=json",
            "--coverage.include",
            "src/a.ts",
        ];
        let limit = ["--coverage.thresholds.functions=100"];
        let (code, text) = output(&[&start[..], &coverage].concat());
        assert_eq!(code, Some(0), "{engine} {text}");
        let report = std::fs::read(it.path("coverage/coverage-final.json")).unwrap();
        let report: Value = serde_json::from_slice(&report).unwrap();
        assert_eq!(report.as_object().unwrap().len(), 1, "{engine} {report}");
        let (code, text) = output(&[&start[..], &coverage, &limit].concat());
        assert_eq!(code, Some(1), "{engine} {text}");
        assert!(text.contains("threshold"), "{engine} {text}");
    }
    let (code, text) = output(&["merge", "--globals"]);
    assert_eq!(code, Some(2), "{text}");
    let (code, text) = output(&["run", "--logHeapUsage"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("in the config of the project"), "{text}");
}

/// Without each flag, the test or the config makes the run fail.
#[test]
fn flags_that_change_the_config_reach_both_engines() {
    let it = project(
        "config-flags",
        &[
            (
                "vitest.config.mjs",
                "export default ({ mode }) => ({ test: { include: [mode === 'own' ? '**/*.test.ts' : 'none'], hookTimeout: 1, coverage: { enabled: true, thresholds: { lines: 101 } } } })\n",
            ),
            ("outside.test.ts", "throw new Error('not in the folder')\n"),
            // A folder with a number as its name.
            (
                "2024/a.test.ts",
                "import { isMainThread } from 'node:worker_threads'
beforeAll(() => new Promise(done => setTimeout(done, 50)))
it.only('x', () => expect(isMainThread).toBe(false))
",
            ),
        ],
    );
    let flags = "--mode own --dir 2024 --globals true --pool threads --hook-timeout=5000 --allowOnly --coverage --no-coverage --fileParallelism false --no-color --maxConcurrency 2 --sequence.shuffle=false";
    let flags: Vec<_> = flags.split(' ').collect();
    for engine in ENGINES {
        let output = milon(&it.0, &[&[engine][..], &flags].concat());
        let text = stdout(&output) + &stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
        assert!(text.contains("Tests  1 passed"), "{engine} {text}");
        assert!(!text.contains("Vitest's own engine"), "{engine} {text}");
    }
    let output = milon(&it.0, &["--mode=own", "--no-isolate"]);
    assert!(stderr(&output).contains("isolate: false"));
    for wrong in [
        &["--dir", "--globals"][..],
        &["--hookTimeout=x"],
        &["--mode"],
    ] {
        let output = milon(&it.0, wrong);
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains(" needs a "), "{said}");
    }
}

/// Vitest's own engine runs them, and milon says why.
#[test]
fn a_test_that_needs_more_than_milon_has_runs_in_vitest() {
    let domain = "import { expect, it, Snapshots } from 'vitest'
expect.extend({ toBeLike: Snapshots.toMatchDomainSnapshot })
it('x', () => { expect(() => expect(1).toBeLike('aria')).toThrow('adapter') })
";
    let modules = "import { EvaluatedModules, it } from 'vitest'\nit('x', () => { new EvaluatedModules() })\n";
    let mixed = "import { describe, it } from 'vitest'\ndescribe.shuffle('x', () => { it('x', () => {}) })\n";
    for (name, reason, test) in [
        ("domain", "domain snapshots", domain),
        ("modules", "EvaluatedModules", modules),
        ("mixed", "random order of Vitest 5.2 and newer", mixed),
    ] {
        // Vitest 4.1 has no snapshots of this kind.
        let since = match name {
            "domain" => (5, 0),
            "mixed" => (5, 2),
            _ => (0, 0),
        };
        if vitest_version() < since {
            continue;
        }
        let it = project(&format!("unfit-{name}"), &[("a.test.js", test)]);
        let output = milon(&it.0, &["--engine=native"]);
        let (text, said) = (stdout(&output), stderr(&output));
        assert_eq!(output.status.code(), Some(0), "{name} {text} {said}");
        assert!(said.contains(&format!("because of {reason}.")), "{said}");
    }
}

#[test]
fn a_test_records_an_artifact_of_its_own() {
    let test = "import { expect, it, recordArtifact } from 'vitest'
it('x', async ({ task }) => {
  const artifact = await recordArtifact(task, { type: 'own:kind', message: 'a' })
  expect(artifact.type).toBe('own:kind')
  expect(task.artifacts).toHaveLength(1)
})
";
    let it = project("artifact", &[("a.test.js", test)]);
    for engine in ENGINES {
        let output = milon(&it.0, &[engine]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
        assert_eq!(stderr(&output), "", "{engine}");
    }
}

/// The next run would read the config again, which takes most of its time.
#[test]
fn changed_keeps_the_config_in_the_cache() {
    let it = Repository::new("changed-cache");
    let cache = it.path("cache");
    let run = |args: &[&str]| {
        let output = command(&it.0)
            .args(args)
            .env("XDG_CACHE_HOME", &cache)
            .env_remove("CI")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let folder = std::fs::read_dir(format!("{cache}/milon/node_modules")).unwrap();
        let config = folder
            .map(|it| it.unwrap().path().join("config.json"))
            .find(|it| it.exists());
        std::fs::metadata(config.unwrap())
            .unwrap()
            .modified()
            .unwrap()
    };
    let first = run(&["a.test"]);
    assert_eq!(run(&["--changed"]), first);
    assert_eq!(run(&["a.test"]), first);
}

#[test]
fn related_runs_the_tests_that_load_a_file() {
    for engine in ENGINES {
        let it = Repository::new(&format!("related{engine}"));
        let output = Command::new(env!("CARGO_BIN_EXE_milon"))
            .args(["related", &it.path("src/a.ts"), engine, "--root"])
            .arg(it.path(""))
            .output()
            .unwrap();
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
        assert!(text.contains("a.test.ts"), "{engine} {text}");
        assert!(!text.contains("b.test.ts"), "{engine} {text}");
    }
}

#[test]
fn unusual_globs_find_the_same_files() {
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let cases = [
        // Two stars next to other text only enter folders in `exclude`.
        ("stars", "include: ['**.test.ts']", 1),
        ("no-stars", "exclude: ['**.test.ts']", 0),
        ("or", "include: ['*.test.ts|src/*.test.ts']", 2),
        // It names a folder, and once every folder was left out.
        ("folder", "exclude: ['**/x']", 2),
    ];
    for (name, config, expected) in cases {
        let config = format!("export default {{ test: {{ {config}, passWithNoTests: true }} }}\n");
        let it = project(
            &format!("glob-{name}"),
            &[
                ("vitest.config.mjs", config.as_str()),
                ("a.test.ts", test),
                ("src/b.test.ts", test),
            ],
        );
        for engine in ENGINES {
            let text = stdout(&milon(&it.0, &[engine]));
            let found = text.lines().filter(|line| line.starts_with('✓')).count();
            assert_eq!(found, expected, "{name} {engine} {text}");
        }
    }
}

#[test]
fn github_gets_the_place_of_a_failure() {
    let output = command("basic")
        .arg("fail")
        .env("GITHUB_ACTIONS", "true")
        .output()
        .unwrap();
    let text = stdout(&output);
    let line = text.lines().find(|line| line.starts_with("::error file="));
    assert!(
        line.is_some_and(|line| line.contains("fail.test.ts,line=5,")),
        "{text}"
    );
}

#[test]
fn github_gets_a_summary_where_vitest_writes_one() {
    let test = "import { expect, it } from 'vitest'
let tries = 0
it('is `flaky`', { retry: 1 }, () => expect(++tries).toBe(2))
it('passes', () => {})
it('fails', () => expect(1).toBe(2))
it.todo('later')
";
    let quiet = "{ test: { reporters: [['github-actions', { jobSummary: { enabled: false } }]] } }";
    let named = "{ test: { reporters: ['default', 'github-actions'] } }";
    let other = "{ test: { reporters: 'default' } }";
    let cases: [(&str, &str, &[&str], bool); 7] = [
        ("unset", "{}", &[], true),
        ("named", named, &[], true),
        ("other", other, &[], false),
        ("quiet", quiet, &[], false),
        ("flag", "{}", &["--reporter=dot"], false),
        ("flag-named", other, &["--reporter=github-actions"], true),
        ("flag-quiet", quiet, &["--reporter=github-actions"], false),
    ];
    for engine in ENGINES {
        for (name, config, args, expected) in cases {
            let what = format!("summary{engine}-{name}");
            let config = format!("export default {config}\n");
            let it = project(
                &what,
                &[("vitest.config.mjs", &config), ("a.test.ts", test)],
            );
            // Another step wrote this.
            it.write("summary.md", "before\n");
            let output = command(&it.0)
                .args([engine])
                .args(args)
                .env("GITHUB_ACTIONS", "true")
                .env("GITHUB_STEP_SUMMARY", it.path("summary.md"))
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{what} {}", stderr(&output));
            let written = std::fs::read_to_string(it.path("summary.md")).unwrap();
            let summary = "before
## milon test report

- **Files**: ❌ **1 failed**
- **Tests**: ❌ **1 failed** · ✅ **2 passed** · 1 todo · 1 flaky

### Flaky tests

These passed only after a retry.

- `a.test.ts > is 'flaky'`

";
            assert_eq!(
                written,
                if expected { summary } else { "before\n" },
                "{what}"
            );
        }
    }
}

#[test]
fn github_gets_one_summary_for_all_parts() {
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let it = project("summary-parts", &[("a.test.ts", test), ("b.test.ts", test)]);
    let github = |mut command: Command| {
        command.env("GITHUB_ACTIONS", "true");
        command.env("GITHUB_STEP_SUMMARY", it.path("summary.md"));
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    };
    // The flags of the parts count, and `milon merge` does not get them.
    for reporter in ["dot", "github-actions"] {
        for shard in ["1/2", "2/2"] {
            let mut part = command(&it.0);
            part.args(["--shard", shard, "--save", &it.path("parts")]);
            part.args(["--reporter", reporter]);
            github(part);
        }
        let summary = it.path("summary.md");
        assert!(!std::path::Path::new(&summary).exists(), "{reporter}");
        let mut merge = Command::new(env!("CARGO_BIN_EXE_milon"));
        merge.args(["merge", &it.path("parts"), "--root", &it.path("")]);
        github(merge);
    }
    let written = std::fs::read_to_string(it.path("summary.md")).unwrap();
    assert_eq!(written.matches("✅ **2 passed**").count(), 2, "{written}");
}

#[test]
fn a_project_without_vite_is_told_so() {
    // Not in `fixtures`, where Node.js finds the packages of the folder above.
    let folder = std::env::temp_dir().join(format!("milon-no-vite-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.test.ts"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_milon"))
        .arg("run")
        .current_dir(&folder)
        .env("XDG_CACHE_HOME", folder.join("cache"))
        .output()
        .unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let errors = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{errors}");
    assert!(
        errors.starts_with("error: Vite is not installed in "),
        "{errors}"
    );
    assert_eq!(errors.lines().count(), 1, "{errors}");
}

/// The plugin makes up a module, reads files of its own kind and changes the others.
const PLUGINS: [(&str, &str); 7] = [
    (
        "vitest.config.mjs",
        "import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
export default {
  plugins: [{
    name: 'mine',
    resolveId: id => (id === 'virtual:mine' ? '\\0mine' : undefined),
    load: id => (id === '\\0mine' ? 'export default 7' : undefined),
    transform(code, id) {
      if (!id.endsWith('.list')) return code.replaceAll('__TWO__', '2')
      const [, from] = /from '(.+)'/.exec(code)
      const types = readFileSync(resolve(dirname(id), from), 'utf8')
      return `import { n } from './n'\\nexport default ${JSON.stringify(types.trim())}.length + n`
    },
  }],
}
",
    ),
    ("src/a.list", "from './letters.ts'\n"),
    ("src/letters.ts", "abc\n"),
    ("src/n.ts", "export const n: number = __TWO__\n"),
    (
        "a.test.ts",
        "import { expect, it, vi } from 'vitest'
import mine from 'virtual:mine'
import list from './src/a.list'
it('compiles', () => expect([mine, list]).toEqual([7, 5]))
it('has the right line', () => expect(1).toBe(1))
",
    ),
    (
        "mock.test.ts",
        "import { expect, it, vi } from 'vitest'
import mine from 'virtual:mine'
import list from './src/a.list'
vi.mock('virtual:mine', () => ({ default: 'fake' }))
vi.mock('./src/n', () => ({ n: 100 }))
it('mocks', () => expect([mine, list]).toEqual(['fake', 103]))
",
    ),
    (
        "fails.test.ts",
        "import { it } from 'vitest'\n\nit('fails', () => {\n  throw new Error('no')\n})\n",
    ),
];

#[test]
fn a_plugin_compiles_and_rust_runs() {
    let it = project("plugins", &PLUGINS);
    let cache = std::env::temp_dir().join(format!("milon-plugins-{}", std::process::id()));
    let run = || {
        let output = command(&it.0)
            .arg("--engine=native")
            .env_remove("CI")
            .env("XDG_CACHE_HOME", &cache)
            .output()
            .unwrap();
        assert_eq!(stderr(&output), "");
        stdout(&output)
    };
    // Nothing that this plugin made may come from an earlier run.
    for _ in 0..2 {
        let text = run();
        assert!(text.contains("Tests  1 failed, 3 passed"), "{text}");
        assert!(text.contains("at fails.test.ts:4:9"), "{text}");
    }
    // Only the plugin reads this one, and its text is not in the result.
    it.write("src/letters.ts", "abcd\n");
    let text = run();
    let folder = std::fs::read_dir(cache.join("milon/node_modules")).unwrap();
    let folder = folder.flatten().next().unwrap().path();
    for file in std::fs::read_dir(folder).unwrap().flatten() {
        assert!(!file.file_name().to_string_lossy().starts_with("vite-"));
    }
    std::fs::remove_dir_all(&cache).unwrap();
    assert!(text.contains("Tests  3 failed"), "{text}");
}

/// Rust leaves these to Vite, one by one.
#[test]
fn a_file_that_rust_cannot_compile_goes_to_vite() {
    let it = project(
        "suffix",
        &[
            ("vitest.config.mjs", "export default {}"),
            ("src/w.ts", "self.onmessage = () => {}\n"),
            (
                "a.test.ts",
                "import { expect, it } from 'vitest'
import W from './src/w.ts?worker'
it('is a class', () => expect(typeof W).toBe('function'))
",
            ),
        ],
    );
    let output = milon(&it.0, &["--engine=native"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert_eq!(stderr(&output), "");
}

/// Vitest runs what milon cannot, and milon the rest. It looks like one run.
#[test]
fn one_project_does_not_take_the_others_to_vitest() {
    let config = "const project = (name, more) => ({ test: { name, include: [`${name}*.test.ts`], ...more } })
export default { test: { projects: [project('mine', {}), project('shared', { isolate: false })] } }";
    let engine =
        "import { it } from 'vitest'\nit('x', () => console.log(process.argv[1], 'ran'))\n";
    let it = project(
        "split",
        &[
            ("vitest.config.mjs", config),
            ("mine.test.ts", engine),
            ("shared.test.ts", engine),
            ("shared2.test.ts", "throw new Error('broken')\n"),
        ],
    );
    let run = |args: &[&str]| {
        let output = milon(&it.0, &[&["--engine=native"], args].concat());
        (
            output.status.code(),
            (stdout(&output) + &stderr(&output)).replace('\\', "/"),
        )
    };
    let (code, text) = run(&[]);
    assert_eq!(code, Some(1), "{text}");
    for part in [
        "shared runs with Vitest's own engine, because of isolate: false.",
        "Files  1 failed, 2 passed",
        "Tests  2 passed",
        "workers/forks.js ran",
        "/worker-",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // The other engine finds nothing, which is no failure.
    for name in ["mine", "shared.test"] {
        let (code, text) = run(&[name]);
        assert_eq!(code, Some(0), "{text}");
        assert!(text.contains("Files  1 passed"), "{text}");
    }
    assert_eq!(run(&["nope"]).0, Some(2));
    // Both must stop at the same failure, so one engine counts.
    let (_, text) = run(&["--bail=1"]);
    assert!(text.contains("This project runs with Vitest's"), "{text}");
}

/// Starts milon for a debugger that never comes. Returns what it said until it waits.
#[cfg(unix)]
/// `host` can be empty, because a port alone is enough.
fn wait_for_debugger(fixture: &str, host: &str) -> String {
    // The port is free again when the listener is gone.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut child = command(fixture)
        .args([
            "--engine=native",
            &format!("--inspect-brk={host}{}", address.port()),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    let lines = std::io::BufReader::new(child.stderr.take().unwrap());
    for line in std::io::BufRead::lines(lines) {
        said += &line.unwrap();
        if said.contains("Debugger listening") {
            break;
        }
    }
    // Not `kill`, which gives milon no chance to end its workers.
    let id = child.id().to_string();
    let status = Command::new("kill").args(["-TERM", &id]).status().unwrap();
    assert!(status.success());
    child.wait().unwrap();
    // The system takes a moment to end the workers.
    let end = Instant::now() + Duration::from_secs(5);
    while std::net::TcpListener::bind(address).is_err() {
        assert!(Instant::now() < end, "a worker stayed behind");
        std::thread::sleep(Duration::from_millis(20));
    }
    said
}

/// Neither engine waits for the other, so one engine runs all when files have to wait.
#[test]
fn projects_that_wait_for_each_other_stay_together() {
    let config = |first: &str, second: &str| {
        format!(
            "const project = (name, more) => ({{ test: {{ name, include: [`${{name}}*.test.ts`], ...more }} }})
export default {{ test: {{ projects: [project('a', {{ isolate: false, {first} }}), project('b', {{ {second} }})] }} }}"
        )
    };
    let plain = config("", "");
    let cases = [
        (
            config("sequence: { groupOrder: 1 }", "sequence: { groupOrder: 2 }"),
            None,
        ),
        (config("", "maxWorkers: 1"), None),
        (plain, Some("--max-workers=1")),
    ];
    for (index, (config, option)) in cases.iter().enumerate() {
        let traces = traces(&["a", "b"]);
        let mut files: Vec<_> = traces.iter().map(|(a, b)| (&**a, &**b)).collect();
        files.push(("vitest.config.mjs", config));
        let it = project(&format!("together{index}"), &files);
        let mut command = command(&it.0);
        command.arg("--engine=native").args(*option);
        let output = command.output().unwrap();
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{index} {said}");
        assert!(
            said.contains("This project runs with Vitest's"),
            "{index} {said}"
        );
        if index == 0 {
            let order = std::fs::read_to_string(it.path("order.txt")).unwrap();
            assert_eq!(order, "a b ");
        }
    }
}

#[test]
fn max_workers_limits_both_engines() {
    let test = "import { appendFileSync } from 'node:fs'
import { it } from 'vitest'
it('x', async () => {
  appendFileSync('trace.txt', '+')
  await new Promise(done => setTimeout(done, 100))
  appendFileSync('trace.txt', '-')
})
";
    for engine in ENGINES {
        let it = project(
            &format!("limit{engine}"),
            &[
                ("vitest.config.mjs", "export default {}"),
                ("a.test.ts", test),
                ("b.test.ts", test),
                ("c.test.ts", test),
            ],
        );
        let output = milon(&it.0, &[engine, "--max-workers=1"]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
        let trace = std::fs::read_to_string(it.path("trace.txt")).unwrap();
        assert_eq!(trace, "+-+-+-", "{engine}");
    }
}

#[cfg(unix)]
#[test]
fn a_debugger_can_attach() {
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let it = project(
        "inspect",
        &[
            ("vitest.config.mjs", "export default {}"),
            ("a.test.ts", test),
        ],
    );
    for host in ["", "127.0.0.1:"] {
        let said = wait_for_debugger(&it.0, host);
        assert!(said.starts_with("Debugger listening on"), "{said}");
    }
    // Two engines would open the same port.
    it.write(
        "vitest.config.mjs",
        "export default { test: { projects: [true, false].map(isolate => ({ test: { name: `${isolate}`, isolate } })) } }",
    );
    let said = wait_for_debugger(&it.0, "127.0.0.1:");
    assert!(said.contains("This project runs with Vitest's"), "{said}");
}

#[test]
fn a_debugger_sees_the_end_of_the_run() {
    // Resumes at each stop, and says how the connection ended.
    let client = "const [address] = process.argv.slice(2)
const [{ webSocketDebuggerUrl }] = await (await fetch(`http://${address}/json/list`)).json()
const socket = new WebSocket(webSocketDebuggerUrl)
let id = 0
const say = method => socket.send(JSON.stringify({ id: ++id, method }))
socket.onopen = () => ['Debugger.enable', 'Runtime.runIfWaitingForDebugger'].forEach(say)
socket.onmessage = ({ data }) => JSON.parse(data).method === 'Debugger.paused' && say('Debugger.resume')
socket.onclose = ({ wasClean }) => console.log(`clean: ${wasClean}`)
";
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let it = project(
        "inspect-end",
        &[
            ("client.mjs", client),
            ("a.test.ts", test),
            ("b.test.ts", test),
        ],
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut milon = command(&it.0)
        .args(["--engine=native", &format!("--inspect-brk={address}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while std::net::TcpStream::connect(address).is_err() {
        assert!(Instant::now() < end, "the debugger never opened");
        std::thread::sleep(Duration::from_millis(50));
    }
    let client = Command::new("node")
        .arg(it.path("client.mjs"))
        .arg(address.to_string())
        .output()
        .unwrap();
    if stdout(&client) != "clean: true\n" {
        // It can still wait for a debugger.
        milon.kill().unwrap();
        panic!("{}{}", stdout(&client), stderr(&client));
    }
    assert_eq!(milon.wait().unwrap().code(), Some(0));
}

/// Stands in for the plugins of Vue and Svelte, whose results stay in the cache.
#[test]
fn the_cache_of_components_is_never_old() {
    let cache = std::env::temp_dir().join(format!("milon-components-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    // Only the second one gets an option, which can read any file.
    let config = |name: &str, plugin: &str| {
        format!(
            "import {{ readFileSync }} from 'node:fs'
import {{ dirname, resolve }} from 'node:path'
const svelte = () => ({{ name: '{name}', transform(code, id) {{
  if (!/\\.(vue|svelte)$/.test(id)) return
  const read = file => readFileSync(resolve(dirname(id), file), 'utf8').trim()
  appendFileSync(resolve(dirname(id), 'compiled.txt'), 'x')
  return 'export default ' + JSON.stringify(read('types.ts') + read('hidden.txt'))
}} }})
export default {{ plugins: [{plugin}] }}
"
        )
        .replace("{ readFileSync }", "{ appendFileSync, readFileSync }")
    };
    // `fs` in the config itself would turn the cache off, so the plugin has a file of its own.
    let run = |it: &Repository| {
        let output = command(&it.0)
            .arg("--engine=native")
            .env_remove("CI")
            .env("XDG_CACHE_HOME", &cache)
            .output()
            .unwrap();
        assert_eq!(stderr(&output), "");
        let text = stdout(&output);
        let shown = text.lines().find_map(|line| line.strip_prefix("got "));
        shown.expect("the test prints").to_owned()
    };
    for (index, (name, extension, call, keeps)) in [
        ("vite:vue", "vue", "plugin()", true),
        ("vite-plugin-svelte", "svelte", "svelte()", true),
        (
            "vite-plugin-svelte",
            "svelte",
            "svelte({ preprocess: 1 })",
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let plugin = config(name, "").replace("const svelte", "export const svelte");
        let component = format!("c.{extension}");
        let test = format!(
            "import {{ it }} from 'vitest'\nimport c from './{component}'\nit('x', () => console.log('got ' + c))\n"
        );
        let import = "import { svelte } from 'component-plugin'\nconst plugin = svelte\n";
        let config = format!("{import}export default {{ plugins: [{call}] }}\n");
        let it = project(
            &format!("components{index}"),
            &[
                ("node_modules/component-plugin/index.js", &plugin),
                (
                    "node_modules/component-plugin/package.json",
                    r#"{ "name": "component-plugin", "type": "module", "main": "index.js" }"#,
                ),
                ("vitest.config.mjs", &config),
                (&component, "import type { T } from './types'\n"),
                ("types.ts", "a"),
                ("hidden.txt", "1"),
                ("a.test.ts", &test),
            ],
        );
        let compiled = || {
            std::fs::read_to_string(it.path("compiled.txt"))
                .unwrap()
                .len()
        };
        assert_eq!(run(&it), "a1");
        assert_eq!(run(&it), "a1");
        assert_eq!(compiled(), if keeps { 1 } else { 2 }, "{call}");
        // Named by the component, so a change is always seen.
        it.write("types.ts", "b");
        assert_eq!(run(&it), "b1", "{call}");
        if !keeps {
            it.write("hidden.txt", "2");
            assert_eq!(run(&it), "b2", "{call}");
            continue;
        }
        // A file that is gone leaves the cache with the next write.
        let moved = format!("d.{extension}");
        std::fs::rename(it.path(&component), it.path(&moved)).unwrap();
        it.write("a.test.ts", &test.replace(&component, &moved));
        assert_eq!(run(&it), "b1");
        let kept: String = std::fs::read_dir(cache.join("milon/node_modules"))
            .unwrap()
            .flatten()
            .filter_map(|folder| {
                std::fs::read_to_string(folder.path().join("vite-0-false.json")).ok()
            })
            .collect();
        assert!(
            kept.contains(&format!("components{index}/{moved}")),
            "{kept}"
        );
        assert!(
            !kept.contains(&format!("components{index}/{component}")),
            "{kept}"
        );
    }
    std::fs::remove_dir_all(&cache).unwrap();
}

#[test]
fn a_broken_on_console_log_fails_the_run() {
    for engine in ENGINES {
        let it = project(
            &format!("broken-logs{engine}"),
            &[
                (
                    "vitest.config.mjs",
                    "export default { test: { onConsoleLog() { throw new Error('boom') } } }",
                ),
                (
                    "a.test.ts",
                    "import { it } from 'vitest'\nit('x', () => console.log('printed'))\n",
                ),
            ],
        );
        let output = milon(&it.0, &[engine]);
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(1), "{engine} {text}");
        assert!(text.contains("Error: boom"), "{engine} {text}");
        assert!(!text.contains("printed"), "{engine} {text}");
    }
}

#[test]
fn a_random_order_says_its_seed() {
    for engine in ENGINES {
        let it = project(
            &format!("seed{engine}"),
            &[
                (
                    "vitest.config.mjs",
                    "export default { test: { sequence: { shuffle: true } } }",
                ),
                (
                    "a.test.ts",
                    "import { it } from 'vitest'\nit('x', () => {})\n",
                ),
            ],
        );
        let text = stdout(&milon(&it.0, &[engine]));
        let seed = text
            .lines()
            .find_map(|line| line.strip_prefix("Random order, with the seed "));
        let seed = seed.unwrap_or_else(|| panic!("{engine} {text}"));
        assert!(seed.parse::<u64>().is_ok(), "{engine} {seed}");
    }
}

#[test]
fn a_filter_can_be_a_whole_path() {
    let path = std::path::PathBuf::from(format!("{FIXTURES}basic/src/pass.test.ts"));
    let path = path.to_str().unwrap();
    let line = std::fs::read_to_string(path).unwrap();
    let line = 1 + line
        .lines()
        .position(|line| line.contains("adds two"))
        .unwrap();
    for engine in ENGINES {
        for (filter, tests) in [
            (path.to_owned(), "2 passed"),
            (format!("{path}:{line}"), "1 passed"),
        ] {
            let output = milon("basic", &[engine, &filter]);
            let text = stdout(&output);
            assert!(text.contains("Files  1 passed"), "{engine} {filter} {text}");
            assert!(text.contains(tests), "{engine} {filter} {text}");
        }
    }
}

#[test]
fn a_filter_does_not_look_at_the_case() {
    let mut filters = vec!["PASS", "./SRC/pass"];
    // What the Tab key of PowerShell writes.
    if cfg!(windows) {
        filters.extend([r"src\pass", r".\src\pass.test.ts"]);
    }
    for engine in ENGINES {
        for filter in &filters {
            let output = milon("basic", &[engine, filter]);
            let text = stdout(&output);
            assert!(text.contains("Files  1 passed"), "{engine} {filter} {text}");
        }
    }
}

/// Some old projects are in Latin-1. Node.js reads their files without an error.
#[test]
fn code_that_is_not_utf_8_runs() {
    let project = project("latin-1", &[("package.json", "{}\n")]);
    let test = b"// @vitest-environment jsdom
// pre\xe7o
import { expect, it } from 'vitest'
import { price } from './price'
it('runs in jsdom', () => expect([price, typeof document]).toEqual([1, 'object']))
";
    std::fs::write(project.path("a.test.ts"), test).unwrap();
    let code = b"// pre\xe7o\nexport const price = 1\n";
    std::fs::write(project.path("price.ts"), code).unwrap();
    for engine in ENGINES {
        let output = milon(&project.0, &[engine]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {}",
            stdout(&output)
        );
    }
}

#[test]
fn an_image_has_the_address_that_vite_gives_it() {
    let test = r"import { expect, it } from 'vitest'
import outside from '../app-assets/logo.png'
import publicFolder from './public/logo.png'
import samePrefix from './public-images/logo.png'
it('has an address', () => {
  expect(publicFolder).toBe('/public/logo.png')
  expect(samePrefix).toBe('/public-images/logo.png')
  expect(outside).toMatch(/^\/@fs\/[^/].*\/app-assets\/logo\.png$/)
})
";
    let project = project(
        "images",
        &[
            ("app/vitest.config.mjs", "export default {}\n"),
            ("app/a.test.ts", test),
            ("app/public/logo.png", "x"),
            ("app/public-images/logo.png", "x"),
            ("app-assets/logo.png", "x"),
        ],
    );
    for engine in ENGINES {
        let output = milon(&format!("{}/app", project.0), &[engine]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {}",
            stdout(&output)
        );
    }
}

/// Not in `isolation`, because such a global ends the process, and that would hide what
/// else leaks there.
#[test]
fn a_global_that_cannot_be_deleted_stays_in_its_file() {
    let test = "import { expect, it } from 'vitest'
it('is the first one', () => {
  expect('FIXED' in globalThis).toBe(false)
  Object.defineProperty(globalThis, 'FIXED', { value: 1 })
})
";
    let project = project(
        "fixed-global",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { maxWorkers: 1 } }\n",
            ),
            ("a.test.ts", test),
            ("b.test.ts", test),
        ],
    );
    for engine in ENGINES {
        let output = milon(&project.0, &[engine]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {}",
            stdout(&output)
        );
    }
}

/// milon gets no chance to end its workers, so Windows has to do it.
#[cfg(windows)]
#[test]
fn a_stuck_test_ends_with_a_killed_milon() {
    let test = "import { writeFileSync } from 'node:fs'
import { it } from 'vitest'
it('blocks its process', () => {
  writeFileSync(new URL('./pid', import.meta.url), `${process.pid}.`)
  // Longer than the waits below, but not forever when this test fails.
  const end = Date.now() + 90_000
  while (Date.now() < end);
})
";
    let project = project("killed", &[("a.test.ts", test)]);
    let mut child = command(&project.0)
        .arg("--engine=native")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let wait = |what: &str, done: &mut dyn FnMut() -> bool| {
        let end = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mut pid = String::new();
    wait("the test never started", &mut || {
        pid = std::fs::read_to_string(project.path("pid")).unwrap_or_default();
        pid.ends_with('.')
    });
    let pid = pid.trim_end_matches('.');
    child.kill().unwrap();
    child.wait().unwrap();
    wait("the worker still runs", &mut || {
        let list = Command::new("tasklist")
            .args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {pid}")])
            .output()
            .unwrap();
        !String::from_utf8_lossy(&list.stdout).contains(&format!("\"{pid}\""))
    });
}

fn merge(fixture: &str, folder: &std::path::Path, report: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_milon"))
        .arg("merge")
        .arg(folder)
        .args(["--root", &format!("{FIXTURES}{fixture}")])
        .arg("--junit")
        .arg(folder.join("junit.xml"))
        .env("REPORT", report)
        .output()
        .unwrap()
}

#[test]
fn since_last_run_leaves_out_what_would_pass_again() {
    let test = |code: &str| format!("import {{ expect, it }} from 'vitest'\n{code}\n");
    let it = project(
        "since",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { globalSetup: './setup.mjs' } }",
            ),
            (
                "setup.mjs",
                "import './more.mjs'\nexport default () => {}\n",
            ),
            ("more.mjs", "export const a = 1\n"),
            ("lib.ts", "export const one = 1\n"),
            ("late.ts", "export const two = 2\n"),
            (
                "loads.test.ts",
                &test("import { one } from './lib'\nit('x', () => expect(one).toBeGreaterThan(0))"),
            ),
            (
                "late.test.ts",
                &test(
                    "const name = './late'\nit('x', async () => expect((await import(name)).two).toBeGreaterThan(0))",
                ),
            ),
            (
                "snapshot.test.ts",
                &test("it('x', () => expect(1).toMatchSnapshot())"),
            ),
            ("fails.test.ts", &test("it('x', () => expect(1).toBe(2))")),
            (
                "thrown.test.ts",
                &test("it('x', () => { setTimeout(() => { throw new Error('late') }) })"),
            ),
        ],
    );
    let cache = std::env::temp_dir().join(format!("milon-since-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let run = |args: &[&str], ci: bool| {
        let mut command = command(&it.0);
        command.args(["run", "--json"]).args(args);
        command.env("XDG_CACHE_HOME", &cache).env_remove("CI");
        if ci {
            command.env("CI", "true");
        }
        let output = command.output().unwrap();
        let events = stdout(&output);
        let files: BTreeSet<_> = events
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["type"] == "file_finished")
            .map(|event| {
                let path = event["file"]["path"].as_str().unwrap();
                path.trim_end_matches(".test.ts").to_owned()
            })
            .collect();
        let files: Vec<_> = files.into_iter().collect();
        (files.join(" "), output.status.code(), events)
    };
    let since = || run(&["--since-last-run"], false);
    let all = "fails late loads snapshot thrown";

    assert_eq!(since().0, all);
    // A test that failed runs again, and so does one with an error outside of it.
    assert_eq!(since().0, "fails thrown");
    it.write("fails.test.ts", &test("it('x', () => {})"));
    it.write("thrown.test.ts", &test("it('x', () => {})"));
    assert_eq!(since().0, "fails thrown");
    let (files, code, _) = since();
    assert_eq!((&*files, code), ("", Some(0)));

    it.write("lib.ts", "export const one = 1\n");
    assert_eq!(since().0, "", "saved without a change");
    // The date is older than the last run.
    it.write("lib.ts", "export const one = 3\n");
    let old = std::time::SystemTime::now() - Duration::from_secs(86_400);
    let file = std::fs::File::options().write(true).open(it.path("lib.ts"));
    file.unwrap().set_modified(old).unwrap();
    assert_eq!(since().0, "loads");
    it.write("late.ts", "export const two = 4\n");
    assert_eq!(since().0, "late", "imported by a name made at run time");
    let snapshot = "__snapshots__/snapshot.test.ts.snap";
    let text = std::fs::read_to_string(it.path(snapshot)).unwrap();
    it.write(snapshot, &text.replace("`1`", "`2`"));
    let (files, code, _) = since();
    assert_eq!((&*files, code), ("snapshot", Some(1)));
    it.write(snapshot, &text);
    assert_eq!(since().0, "snapshot");

    // Some tests of the file did not run, so nobody knows whether they pass.
    it.write("lib.ts", "export const one = 5\n");
    run(&["--since-last-run", "-t", "nothing"], false);
    assert_eq!(since().0, "loads");

    it.write("lib.ts", "export const one = 1\n");
    assert_eq!(since().0, "loads");
    std::fs::create_dir_all(it.path("__mocks__")).unwrap();
    it.write("__mocks__/lib.ts", "export const one = 7\n");
    // All of these are next to it, and each of them could mock it.
    assert_eq!(since().0, all);

    it.write("more.mjs", "export const a = 2\n");
    assert_eq!(since().0, all, "globalSetup");
    let config = "export default { test: { globalSetup: './setup.mjs', retry: 1 } }";
    it.write("vitest.config.mjs", config);
    assert_eq!(since().0, all, "the config");
    assert_eq!(since().0, "");

    let (files, _, events) = run(&["--since-last-run"], true);
    assert_eq!(files, all);
    assert!(events.contains("runs every test here"), "{events}");
    let (files, _, events) = run(&["--since-last-run", "--engine=vitest"], false);
    assert_eq!(files, all);
    assert!(events.contains("so all of them run"), "{events}");
    let _ = std::fs::remove_dir_all(&cache);
}

/// Both files run in one process, which has the code of the first when the second asks for it.
#[test]
fn since_last_run_knows_what_every_file_used() {
    let test = |code: &str| format!("import {{ expect, it, vi }} from 'vitest'\n{code}\n");
    let late = test(
        "it('x', async () => expect((await import([process.cwd(), 'late.ts'].join('/'))).v).toBeGreaterThan(0))",
    );
    let mock = test(
        "import { v } from './real'\nvi.mock('./real')\nit('x', () => expect(v).toBeGreaterThan(0))",
    );
    let it = project(
        "since-used",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { maxWorkers: 1 } }",
            ),
            ("late.ts", "export const v = 1\n"),
            ("real.ts", "export const v = 1\n"),
            ("needed.cjs", "module.exports = 1\n"),
            ("late-a.test.ts", &late),
            ("late-b.test.ts", &late),
            ("mock-a.test.ts", &mock),
            ("mock-b.test.ts", &mock),
            (
                "file.test.ts",
                &test("it('x', () => expect('text').toMatchFileSnapshot('./out.txt'))"),
            ),
            (
                "require.test.ts",
                &test(
                    "import { createRequire } from 'node:module'\nit('x', () => expect(createRequire(import.meta.url)('./needed.cjs')).toBeGreaterThan(0))",
                ),
            ),
            (
                "missing.test.ts",
                &test(
                    "const name = './comes-later'\nit('x', () => expect(import(name)).rejects.toThrow())",
                ),
            ),
        ],
    );
    std::fs::create_dir_all(it.path("__mocks__")).unwrap();
    it.write("__mocks__/real.ts", "export const v = 2\n");
    let cache = std::env::temp_dir().join(format!("milon-since-used-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let run = |args: &[&str]| {
        let mut command = command(&it.0);
        command.args(["run", "--json"]).args(args);
        command.env("XDG_CACHE_HOME", &cache).env_remove("CI");
        let events = stdout(&command.output().unwrap());
        let files: BTreeSet<_> = events
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["type"] == "file_finished")
            .map(|event| {
                let path = event["file"]["path"].as_str().unwrap();
                path.trim_end_matches(".test.ts").to_owned()
            })
            .collect();
        files.into_iter().collect::<Vec<_>>().join(" ")
    };
    let since = || run(&["--since-last-run"]);
    since();
    assert_eq!(since(), "missing", "the file can come at any time");
    it.write("late.ts", "export const v = 3\n");
    assert_eq!(since(), "late-a late-b missing");
    it.write("__mocks__/real.ts", "export const v = 4\n");
    assert_eq!(since(), "missing mock-a mock-b");
    it.write("needed.cjs", "module.exports = 2\n");
    assert_eq!(since(), "missing require");
    it.write("out.txt", "other");
    assert_eq!(since(), "file missing");
    it.write("out.txt", "text");
    assert_eq!(since(), "file missing");
    assert_eq!(since(), "missing");
    // It fails without the flag, and comes back as it was.
    it.write("late.ts", "export const v = -1\n");
    run(&["late-a"]);
    it.write("late.ts", "export const v = 3\n");
    assert_eq!(since(), "late-a missing");
    let _ = std::fs::remove_dir_all(&cache);
}

/// The last file changes what the others used, like someone who saves during a long run.
#[test]
fn since_last_run_notices_what_changes_during_the_run() {
    let test = |code: &str| format!("import {{ expect, it }} from 'vitest'\n{code}\n");
    let it = project(
        "since-during",
        &[
            (
                "vitest.config.mjs",
                "const part = (name, groupOrder) => ({ test: { name, include: [`${name}*.test.ts`], sequence: { groupOrder } } })\nexport default { test: { projects: [part('uses', 1), part('changes', 2)] } }",
            ),
            ("needed.cjs", "module.exports = 1\n"),
            (
                "uses-require.test.ts",
                &test(
                    "import { createRequire } from 'node:module'\nit('x', () => expect(createRequire(import.meta.url)('./needed.cjs')).toBe(1))",
                ),
            ),
            (
                "uses-snapshot.test.ts",
                &test("it('x', () => expect(1).toMatchSnapshot())"),
            ),
            (
                "changes.test.ts",
                &test(
                    "import { readFileSync, writeFileSync } from 'node:fs'\nit('x', () => {\n  const snapshot = '__snapshots__/uses-snapshot.test.ts.snap'\n  writeFileSync('needed.cjs', 'module.exports = 2')\n  writeFileSync(snapshot, readFileSync(snapshot, 'utf8').replace('`1`', '`2`'))\n})",
                ),
            ),
        ],
    );
    let cache = std::env::temp_dir().join(format!("milon-since-during-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let since = || {
        let mut command = command(&it.0);
        command.args(["run", "--since-last-run"]);
        command.env("XDG_CACHE_HOME", &cache).env_remove("CI");
        stdout(&command.output().unwrap())
    };
    let first = since();
    assert!(first.contains("Files  3 passed"), "{first}");
    let second = since();
    assert!(second.contains("Files  2 failed"), "{second}");
    let _ = std::fs::remove_dir_all(&cache);
}

/// Counts its runs in a file, because nothing stays in memory between two of them.
fn unstable(name: &str, body: &str) -> Repository {
    let test = format!(
        "import {{ existsSync, readFileSync, writeFileSync }} from 'node:fs'
import {{ expect, it }} from 'vitest'
it('x', async () => {{
  const run = (existsSync('runs.txt') ? Number(readFileSync('runs.txt', 'utf8')) : 0) + 1
  writeFileSync('runs.txt', String(run))
  console.log(`printed in ${{run}}`)
  {body}
}}, 0)
"
    );
    project(
        name,
        &[
            (
                "vitest.config.mjs",
                "export default { test: { projects: [{ test: { name: 'one', retry: 5, globalSetup: './setup.mjs', typecheck: { enabled: true } } }] } }",
            ),
            (
                "setup.mjs",
                "import { appendFileSync } from 'node:fs'\nexport default () => {\n  appendFileSync('setup.txt', 'up ')\n  return () => appendFileSync('setup.txt', 'down ')\n}\n",
            ),
            (
                "types.test-d.ts",
                "import { expectTypeOf, it } from 'vitest'\nit('t', () => { expectTypeOf(1).toEqualTypeOf<number>() })\n",
            ),
            ("a.test.ts", &test),
        ],
    )
}

#[test]
fn until_fail_finds_a_test_that_fails_sometimes() {
    let it = unstable("until-fail", "expect(run).not.toBe(3)");
    for engine in ENGINES {
        for file in ["runs.txt", "setup.txt"] {
            let _ = std::fs::remove_file(it.path(file));
        }
        let output = milon(&it.0, &["run", engine, "--until-fail"]);
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(text.contains("✓ run 2  1 passed"), "{text}");
        assert!(text.contains("expected 3 not to be 3"), "{text}");
        assert!(
            text.contains("Run 3 of 100 failed. The 2 before it passed."),
            "{text}"
        );
        // What passed says nothing about the failure.
        assert!(text.contains("printed in 3"), "{text}");
        assert!(!text.contains("printed in 2"), "{text}");
        let setup = std::fs::read_to_string(it.path("setup.txt")).unwrap();
        assert_eq!(setup, "up down ", "once for all runs");

        std::fs::remove_file(it.path("runs.txt")).unwrap();
        let output = milon(&it.0, &["run", engine, "--until-fail=2"]);
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert!(text.contains("All 2 runs passed."), "{text}");
    }
    // Vitest looks for the type tests by itself when it follows the imports.
    it.write("lib.ts", "export const one = 1\n");
    it.write(
        "types.test-d.ts",
        "import { expectTypeOf, it } from 'vitest'\nimport { one } from './lib'\nit('t', () => { expectTypeOf(one).toEqualTypeOf<string>() })\n",
    );
    it.write(
        "a.test.ts",
        "import { it } from 'vitest'\nimport './lib'\nit('x', () => {})\n",
    );
    for engine in ENGINES {
        let output = command(&it.0)
            .args(["related", engine, "--until-fail=2"])
            .arg(it.path("lib.ts"))
            .output()
            .unwrap();
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert!(text.contains("✓ run 2  1 passed"), "{text}");
    }
    for flag in ["--until-fail", "--since-last-run"] {
        let output = milon(&it.0, &["run", flag, "--coverage"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("measures no coverage"));
    }
}

#[cfg(unix)]
#[test]
fn a_signal_shows_what_the_last_run_did() {
    use std::io::{BufRead, BufReader, Read};

    let it = unstable("until-ctrl-c", "if (run === 3) await new Promise(() => {})");
    // With `globalSetup` and type tests, Vitest runs all of it, and its workers do not hear a
    // Ctrl-C while they start.
    it.write("vitest.config.mjs", "export default {}");
    // A CI ends a run that hangs with the second one.
    for (signal, expected) in [
        ("-INT", "Stopped in run 3 of 100. The 2 before it passed."),
        ("-TERM", "printed in 3"),
    ] {
        let _ = std::fs::remove_file(it.path("runs.txt"));
        let mut child = command(&it.0)
            .args(["run", "--until-fail"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("run 2") {
            line.clear();
            assert!(output.read_line(&mut line).unwrap() > 0, "it ended");
        }
        // The log is on its way when the test has written this.
        while std::fs::read_to_string(it.path("runs.txt")).unwrap_or_default() != "3" {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        let id = child.id().to_string();
        let sent = Command::new("kill").args([signal, &id]).status().unwrap();
        assert!(sent.success());
        let mut rest = String::new();
        output.read_to_string(&mut rest).unwrap();
        assert!(rest.contains(expected), "{rest}");
        assert_eq!(child.wait().unwrap().code(), Some(130));
    }
}

/// The two slow files go to different parts, also when Vitest runs one of them.
#[test]
fn parts_can_take_equally_long() {
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let names = ["a", "b", "c", "d", "e", "f"].map(|it| format!("{it}.test.ts"));
    let files: Vec<_> = names.iter().map(|it| (&**it, test)).collect();
    let it = project("times", &files);
    let times = it.path("times.json");
    let write = |slow: [&str; 2]| {
        let all = names.iter().map(|name| {
            let time = if slow.contains(&&**name) { 900 } else { 10 };
            format!("\"{name}\": {time}")
        });
        let all: Vec<_> = all.collect();
        std::fs::write(&times, format!("{{{}}}", all.join(","))).unwrap();
    };
    let run = |part: &str, engine: &str, save: &str| {
        let output = milon(
            &it.0,
            &[engine, part, "--shard-times", &times, "--save", save],
        );
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let text = stdout(&output);
        let ran = names.iter().filter(|name| text.contains(&***name));
        ran.cloned().collect::<BTreeSet<_>>()
    };
    for slow in [["a.test.ts", "b.test.ts"], ["c.test.ts", "f.test.ts"]] {
        write(slow);
        let parts = it.path("parts");
        let _ = std::fs::remove_dir_all(&parts);
        let [first, second] = [
            run("--shard=1/2", ENGINES[0], &parts),
            run("--shard=2/2", ENGINES[1], &parts),
        ];
        assert_eq!((first.len(), second.len()), (3, 3));
        assert!(first.is_disjoint(&second), "{first:?} {second:?}");
        assert!(first.contains(slow[0]) != first.contains(slow[1]));
        // Merged, they say how long each file took now.
        let new = it.path("new.json");
        let output = Command::new(env!("CARGO_BIN_EXE_milon"))
            .args(["merge", &parts, "--root", &format!("{FIXTURES}{}", it.0)])
            .args(["--times", &new])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let new: Value = serde_json::from_str(&std::fs::read_to_string(new).unwrap()).unwrap();
        assert_eq!(new.as_object().unwrap().len(), names.len());
    }

    // One machine has other times, so a file can be in no part.
    let parts = it.path("mixed");
    run("--shard=1/2", ENGINES[1], &parts);
    write(["a.test.ts", "d.test.ts"]);
    run("--shard=2/2", ENGINES[1], &parts);
    let output = merge(&it.0, std::path::Path::new(&parts), "");
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("different times"));

    let output = milon(&it.0, &["--shard=1/2", "--shard-times=none.json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("milon merge --times"));
}

#[test]
fn parts_of_an_older_run_do_not_count() {
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let it = project("old-parts", &[("a.test.js", test), ("b.test.js", test)]);
    let folder = std::path::PathBuf::from(it.path("parts"));
    let save = format!("--save={}", folder.display());
    let part = |shard: &str| milon(&it.0, &[shard, &save]).status.code();
    assert_eq!([part("--shard=1/2"), part("--shard=2/2")], [Some(0); 2]);
    assert_eq!(merge(&it.0, &folder, "").status.code(), Some(0));
    assert_eq!(part("--shard=1/2"), Some(0));
    let output = merge(&it.0, &folder, "");
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("part 2/2 is missing"));
}

#[test]
fn a_part_with_a_failing_teardown_did_not_finish() {
    for engine in ENGINES {
        let folder = std::env::temp_dir().join(format!("milon-td{engine}-{}", std::process::id()));
        let save = format!("--save={}", folder.display());
        let output = milon("failing-teardown", &[engine, &save]);
        assert_eq!(output.status.code(), Some(1), "{engine}");
        let output = merge("failing-teardown", &folder, "");
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(output.status.code(), Some(2), "{engine}");
        let errors = stderr(&output);
        assert!(errors.contains("part 1/1 did not finish"), "{errors}");
    }
}

#[test]
fn parts_without_anything_to_run_pass() {
    let config = "export default { test: { passWithNoTests: true } }";
    let it = project("empty-parts", &[("vitest.config.mjs", config)]);
    let folder = std::path::PathBuf::from(it.path("parts"));
    let save = format!("--save={}", folder.display());
    for shard in ["--shard=1/2", "--shard=2/2"] {
        assert_eq!(milon(&it.0, &[shard, &save]).status.code(), Some(0));
    }
    let output = merge(&it.0, &folder, "");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn parts_can_be_inside_the_folder_of_the_coverage() {
    for engine in ENGINES {
        let test = "import { it } from 'vitest'\nit('x', () => {})\n";
        let it = project(&format!("inside{engine}"), &[("a.test.js", test)]);
        let folder = std::path::PathBuf::from(it.path("coverage/parts"));
        let save = format!("--save={}", folder.display());
        let output = milon(&it.0, &[engine, "--coverage", &save]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {}",
            stderr(&output)
        );
        // Here too: the merge would take a lock left behind, and hide it.
        assert_eq!(coverage_locks(&it.0), Vec::<String>::new(), "{engine}");
        let output = merge(&it.0, &folder, "");
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {}",
            stderr(&output)
        );
        assert_eq!(coverage_locks(&it.0), Vec::<String>::new(), "{engine}");
    }
}

/// From Vitest 5, a run locks the folder of its report with a file in the temporary folder. One
/// left behind stops a later run when its process id is in use again, which is common on Windows.
fn coverage_locks(project: &str) -> Vec<String> {
    let folder = format!("/{project}/coverage\"");
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|it| {
            it.file_name()
                .to_string_lossy()
                .starts_with("vitest-coverage-")
        })
        .filter_map(|it| std::fs::read_to_string(it.path()).ok())
        .filter(|text| text.contains(&folder))
        .collect()
}

/// Another run holds the folder of the report. This one stops, and leaves the files of that run.
#[test]
fn a_report_folder_in_use_is_left_alone() {
    // Older ones have no lock.
    if vitest_major() < 5 {
        return;
    }
    // The lock of Vitest, as if this test were the run that holds the folder.
    let hold = r#"
        const { createHash } = require('node:crypto')
        const [folder, pid] = process.argv.slice(1)
        const reports = require('node:path').resolve(folder).replaceAll('\\', '/')
        const hash = createHash('sha256').update(reports).digest('hex').slice(0, 16)
        const lock = require('node:path').join(require('node:os').tmpdir(), `vitest-coverage-${hash}.lock`)
        require('node:fs').writeFileSync(lock, JSON.stringify({ pid: Number(pid), reportsDirectory: reports }))
        process.stdout.write(lock)
    "#;
    for engine in ENGINES {
        let test = "import { it } from 'vitest'\nit('x', () => {})\n";
        let files = [("a.test.js", test), ("coverage/.tmp/other.json", "{}")];
        let it = project(&format!("in-use{engine}"), &files);
        let pid = std::process::id().to_string();
        let lock = Command::new("node")
            .args(["-e", hold, &it.path("coverage"), &pid])
            .output()
            .unwrap();
        let output = milon(&it.0, &[engine, "--coverage"]);
        let _ = std::fs::remove_file(String::from_utf8(lock.stdout).unwrap());
        let text = format!("{}{}", stdout(&output), stderr(&output));
        assert!(text.contains("already in use"), "{engine} {text}");
        assert!(
            std::path::Path::new(&it.path("coverage/.tmp/other.json")).exists(),
            "{engine}"
        );
    }
}

#[test]
fn require_gives_the_same_packages_as_import() {
    let shares = "import { expect, it } from 'vitest'
import { createRequire } from 'node:module'
import { o } from 'user-package'
it('in a helper', () => expect(require('./helper.cjs').o).toBe(o))
it('with createRequire', () => expect(createRequire(import.meta.url)('used-package').o).toBe(o))
it('without its cache', () => {
  delete require.cache[require.resolve('used-package')]
  expect(require('used-package').o).not.toBe(o)
})
";
    let late = "import { expect, it } from 'vitest'
it('in a helper that comes first', async () => {
  const { o } = require('./helper.cjs')
  expect((await import('user-package')).o).toBe(o)
})
";
    let stub = "import { expect, it } from 'vitest'
it('a stub in the cache', () => {
  const id = require.resolve('used-package')
  require.cache[id] = { id, filename: id, loaded: true, exports: { o: 'stub' } }
  expect(require('used-package').o).toBe('stub')
  expect(require('user-package').o).toBe('stub')
})
it.runIf(false)('loads it', () => import('user-package'))
";
    let state = "import { expect, it } from 'vitest'
it('a new ES module', () => expect(require('./state.mjs').state.runs++).toBe(0))
";
    let files = [
        (
            "vitest.config.mjs",
            "import { fileURLToPath } from 'node:url'\nexport default { test: { maxWorkers: 1, alias: { 'user-package': fileURLToPath(new URL('./lib/node_modules/user-package/index.js', import.meta.url)) } } }",
        ),
        ("lib/node_modules/used-package/index.js", "exports.o = {}\n"),
        (
            "lib/node_modules/user-package/index.js",
            "exports.o = require('used-package').o\n",
        ),
        ("lib/node_modules/used-package/package.json", "{}"),
        ("lib/node_modules/user-package/package.json", "{}"),
        (
            "helper.cjs",
            "exports.o = require('./lib/node_modules/used-package/index.js').o\n",
        ),
        ("state.mjs", "export const state = { runs: 0 }\n"),
        (
            "shares.test.js",
            &shares.replace(
                "'used-package'",
                "'./lib/node_modules/used-package/index.js'",
            ),
        ),
        ("late.test.js", late),
        (
            "stub.test.js",
            &stub
                .replace(
                    "require('user-package')",
                    "require('./lib/node_modules/user-package/index.js')",
                )
                .replace(
                    "'used-package'",
                    "'./lib/node_modules/used-package/index.js'",
                ),
        ),
        ("a.test.js", state),
        ("b.test.js", state),
    ];
    for engine in ENGINES {
        let it = project(&format!("one-copy{engine}"), &files);
        let text = stdout(&milon(&it.0, &[engine]));
        assert!(text.contains("Files  5 passed"), "{engine} {text}");
    }
}

/// The parts together say the same as one run of everything.
#[test]
fn parts_make_the_coverage_of_a_whole_run() {
    for engine in ENGINES {
        let id = std::process::id();
        let folder = std::env::temp_dir().join(format!("milon-parts{engine}-{id}"));
        let _ = std::fs::remove_dir_all(&folder);
        let report = |name: &str| folder.join(name).to_str().unwrap().to_owned();
        let run = |args: &[&str], report: &str| {
            let output = command("coverage-cases")
                .args([engine, "--coverage"])
                .args(args)
                .env("REPORT", report)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(0),
                "{engine} {}",
                stderr(&output)
            );
        };
        run(&[], &report("whole"));
        let parts = folder.join("parts");
        let save = format!("--save={}", parts.display());
        run(&["--shard=1/2", &save], &report("part"));
        let output = merge("coverage-cases", &parts, &report("merged"));
        assert_eq!(output.status.code(), Some(2), "{engine}");
        assert!(stderr(&output).contains("part 2/2 is missing"), "{engine}");

        run(&["--shard=2/2", &save], &report("part"));
        let output = merge("coverage-cases", &parts, &report("merged"));
        let text = stdout(&output);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{engine} {text} {}",
            stderr(&output)
        );
        assert!(text.contains("Files  4 passed"), "{engine} {text}");
        let junit = std::fs::read_to_string(parts.join("junit.xml")).unwrap();
        assert!(junit.contains(r#"tests="4""#), "{engine} {junit}");
        let [whole, merged] = ["whole", "merged"].map(|name| {
            let text = std::fs::read(folder.join(name).join("coverage-final.json")).unwrap();
            counts(&serde_json::from_slice(&text).unwrap())
        });
        assert_eq!(whole, merged, "{engine}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

#[test]
fn a_merge_knows_what_failed() {
    let test = "import { expect, it } from 'vitest'\nimport { f } from './f'\n";
    let it = project(
        "merge",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { coverage: { include: ['f.ts'], reporter: [], thresholds: { functions: 100 } } } }",
            ),
            (
                "f.ts",
                "export const f = () => 1\nexport const g = () => 2\n",
            ),
            (
                "a.test.ts",
                &format!("{test}it('x', () => expect(f()).toBe(1))\n"),
            ),
            (
                "b.test.ts",
                &format!("{test}it('y', () => expect(f()).toBe(1))\n"),
            ),
        ],
    );
    let folder = std::path::PathBuf::from(it.path("parts"));
    let save = format!("--save={}", folder.display());
    let part = |shard: &str, args: &[&str]| milon(&it.0, &[&[shard, &save], args].concat());
    for shard in ["--shard=1/2", "--shard=2/2"] {
        // Only the merge knows if the threshold is missed.
        assert_eq!(part(shard, &["--coverage"]).status.code(), Some(0));
    }
    let output = merge(&it.0, &folder, "");
    assert_eq!(output.status.code(), Some(1), "{}", stdout(&output));
    assert!(stderr(&output).contains("threshold"), "{}", stderr(&output));

    // One part without files measures nothing, and the threshold still counts.
    std::fs::remove_dir_all(&folder).unwrap();
    for shard in ["--shard=1/3", "--shard=2/3", "--shard=3/3"] {
        part(shard, &["--coverage"]);
    }
    let output = merge(&it.0, &folder, "");
    assert_eq!(output.status.code(), Some(1), "{}", stdout(&output));
    assert!(stderr(&output).contains("threshold"), "{}", stderr(&output));
    std::fs::remove_dir_all(&folder).unwrap();
    part("--shard=1/2", &["--coverage"]);
    part("--shard=2/2", &[]);
    let output = merge(&it.0, &folder, "");
    assert_eq!(output.status.code(), Some(2), "{}", stdout(&output));
    assert!(
        stderr(&output).contains("part 2/2 has no coverage"),
        "{}",
        stderr(&output)
    );

    it.write("a.test.ts", "throw new Error('broken')\n");
    let codes = ["--shard=1/2", "--shard=2/2"].map(|shard| part(shard, &[]).status.code());
    assert!(codes.contains(&Some(1)) && codes.contains(&Some(0)));
    let output = merge(&it.0, &folder, "");
    let text = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Files  1 failed, 1 passed"), "{text}");
    assert!(text.contains("Error: broken"), "{text}");
}

#[test]
fn a_config_that_does_not_load_is_reported_once() {
    // Each Vite words a syntax error in its own way, but all of them say that the build failed.
    for (name, config, said) in [
        ("config-syntax", "export default {\n", "Build failed"),
        (
            "config-throws",
            "throw new Error('no config today')\n",
            "no config today",
        ),
    ] {
        let it = project(name, &[("vitest.config.mjs", config)]);
        let output = milon(&it.0, &[]);
        let errors = stderr(&output);
        let text = stdout(&output) + &errors;
        assert_eq!(output.status.code(), Some(2), "{name} {text}");
        assert!(!errors.contains("own engine"), "{name} {errors}");
        let start = "error: the config cannot be used:";
        assert_eq!(errors.matches(start).count(), 1, "{name} {errors}");
        assert_eq!(text.matches(said).count(), 1, "{name} {text}");
    }
}

/// A folder that is only a link to another one.
fn link(target: &str, link: &str) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    // Other links need more rights on Windows.
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, target].map(|path| path.replace('/', "\\")))
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn globs_find_the_same_files() {
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let config = "export default { test: {
  dir: 'app',
  include: ['./src/**/*.test.ts', '../shared/**/*.test.ts', 'linked/*.test.ts', `${import.meta.dirname.replaceAll('\\\\', '/')}/other/*.test.ts`],
  exclude: ['src/e2e/', `${import.meta.dirname.replaceAll('\\\\', '/')}/app/src/slow/**`],
} }
";
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let it = project(
            &format!("globs-{index}"),
            &[
                ("vitest.config.mjs", config),
                ("app/src/a.test.ts", test),
                ("app/src/e2e/no.test.ts", test),
                ("app/src/slow/no.test.ts", test),
                ("shared/x/b.test.ts", test),
                ("other/c.test.ts", test),
                ("elsewhere/d.test.ts", test),
            ],
        );
        link(&it.path("elsewhere"), &it.path("app/linked"));
        let (code, files, text) = it.run(&[engine]);
        let expected = [
            "app/linked/d.test.ts",
            "app/src/a.test.ts",
            "other/c.test.ts",
            "shared/x/b.test.ts",
        ];
        assert_eq!(files, expected, "{engine} {text}");
        assert_eq!(code, Some(0), "{engine} {text}");
        assert!(!text.contains("warning"), "{engine} {text}");
    }
}

#[test]
fn a_comment_gives_tags_to_the_whole_file() {
    let config = "export default { test: { tags: [{ name: 'slow' }, { name: 'db/x' }] } }\n";
    let failing = "import { it } from 'vitest'\nit('x', () => { throw new Error('ran') })\n";
    let tagged = format!("/**\n * @module-tag slow\n * @module-tag db/x\n */\n{failing}");
    let unknown = format!("// @module-tag nobody\n{failing}");
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let it = project(
            &format!("module-tag-{index}"),
            &[
                ("vitest.config.mjs", config),
                ("tagged.test.ts", &tagged),
                ("unknown.test.ts", &unknown),
            ],
        );
        let output = milon(&it.0, &[engine, "tagged", "--tags-filter=slow && db/x"]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{engine} {}",
            stdout(&output)
        );
        assert!(stdout(&output).contains("ran"), "{engine}");
        let output = milon(&it.0, &[engine, "unknown"]);
        assert!(
            stdout(&output).contains("nobody"),
            "{engine} {}",
            stdout(&output)
        );
    }
}

/// One worker runs all of them.
#[test]
fn ssr_stays_true_after_the_first_file() {
    let test = "import { expect, it } from 'vitest'\nit('x', () => expect(import.meta.env.SSR).toBe(true))\n";
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let it = project(
            &format!("ssr-{index}"),
            &[
                (
                    "vitest.config.mjs",
                    "export default { test: { maxWorkers: 1 } }\n",
                ),
                ("a.test.ts", test),
                ("b.test.ts", test),
                ("c.test.ts", test),
            ],
        );
        let (code, files, text) = it.run(&[engine]);
        assert_eq!((code, files.len()), (Some(0), 3), "{engine} {text}");
    }
}

/// Names and contents.
type Files = &'static [(&'static str, &'static str)];

/// Small projects where the config, a package or a `tsconfig.json` decides the result. The last
/// value says whether the test passes.
#[test]
fn projects_have_the_same_result_in_both_engines() {
    const CLASS: &str = "import { expect, it } from 'vitest'\nclass A { constructor() { this.init() } init() {} }\nclass B extends A { name: string; init() { this.name = 'a' } }\nit('x', () => expect(new B().name).toBe('a'))\n";
    const DECORATOR: &str = "import { expect, it } from 'vitest'\nconst mark = (it: any) => it\n@mark class A {}\nit('x', () => expect(A).toBeTypeOf('function'))\n";
    let cases: [(&str, Files, bool); 18] = [
        (
            "variables-of-the-config",
            &[
                (
                    "vitest.config.mjs",
                    "process.env.TZ = 'Asia/Tokyo'\nprocess.env.FROM_CONFIG = 'yes'\ndelete process.env.CARGO_MANIFEST_DIR\nexport default {}\n",
                ),
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'\nit('x', () => expect([new Date(0).getHours(), process.env.FROM_CONFIG, process.env.CARGO_MANIFEST_DIR]).toEqual([9, 'yes', undefined]))\n",
                ),
            ],
            true,
        ),
        (
            "development-condition",
            &[
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'\nimport { key } from 'core'\nimport { key as same } from 'wrap'\nit('x', () => expect([key, same]).toEqual(['development', 'development']))\n",
                ),
                (
                    "node_modules/core/package.json",
                    r#"{"name":"core","type":"module","exports":{"development":"./dev.js","default":"./prod.js"}}"#,
                ),
                (
                    "node_modules/core/dev.js",
                    "export const key = 'development'\n",
                ),
                (
                    "node_modules/core/prod.js",
                    "export const key = 'production'\n",
                ),
                (
                    "node_modules/wrap/package.json",
                    r#"{"name":"wrap","type":"module","exports":"./index.js"}"#,
                ),
                ("node_modules/wrap/index.js", "export { key } from 'core'\n"),
            ],
            true,
        ),
        (
            "untyped-package",
            &[
                (
                    "a.test.ts",
                    "import { expect, it, vi } from 'vitest'\nimport { value } from 'ui'\nimport { typed } from 'typed'\nimport 'ui/style.css'\nvi.mock('inner', () => ({ value: 'mocked' }))\nit('x', () => expect([value, typed]).toEqual(['mocked', 1]))\n",
                ),
                (
                    "node_modules/ui/package.json",
                    r#"{"name":"ui","main":"index.js"}"#,
                ),
                (
                    "node_modules/ui/index.js",
                    "import './style.css'\nexport { value } from 'inner'\n",
                ),
                ("node_modules/ui/style.css", "a { color: red }\n"),
                (
                    "node_modules/inner/package.json",
                    r#"{"name":"inner","main":"index.js"}"#,
                ),
                ("node_modules/inner/index.js", "exports.value = 'real'\n"),
                (
                    "node_modules/typed/package.json",
                    r#"{"name":"typed","type":"module","exports":"./index.ts"}"#,
                ),
                (
                    "node_modules/typed/index.ts",
                    "export const typed: number = 1\n",
                ),
            ],
            true,
        ),
        (
            "name-of-a-builtin",
            &[
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'\nimport { own } from 'punycode'\nit('x', () => expect(own).toBeUndefined())\n",
                ),
                (
                    "b.test.ts",
                    "// @vitest-environment jsdom\nimport { expect, it } from 'vitest'\nimport { own } from 'punycode'\nit('x', () => expect(own).toBe(true))\n",
                ),
                (
                    "node_modules/punycode/package.json",
                    r#"{"name":"punycode","main":"index.js"}"#,
                ),
                ("node_modules/punycode/index.js", "exports.own = true\n"),
            ],
            true,
        ),
        (
            "tsconfig-without-target",
            &[("a.test.ts", CLASS), ("tsconfig.json", "{}")],
            true,
        ),
        (
            "tsconfig-with-target",
            &[
                ("a.test.ts", CLASS),
                (
                    "tsconfig.json",
                    r#"{"compilerOptions":{"target":"es2022"}}"#,
                ),
            ],
            false,
        ),
        (
            "tsconfig-references",
            &[
                ("src/a.test.ts", DECORATOR),
                (
                    "tsconfig.json",
                    r#"{"files":[],"references":[{"path":"./tsconfig.app.json"}]}"#,
                ),
                (
                    "tsconfig.app.json",
                    r#"{"compilerOptions":{"experimentalDecorators":true},"include":["src"]}"#,
                ),
            ],
            true,
        ),
        (
            "tsconfig-paths-of-a-package",
            &[
                (
                    "vitest.config.mjs",
                    "export default { resolve: { tsconfigPaths: true } }\n",
                ),
                ("tsconfig.json", "{}"),
                (
                    "packages/a/tsconfig.json",
                    r#"{"compilerOptions":{"paths":{"own/*":["./src/*"]}}}"#,
                ),
                ("packages/a/src/b.ts", "export const b: number = 1\n"),
                (
                    "packages/a/a.test.ts",
                    "import { expect, it } from 'vitest'\nimport { b } from 'own/b'\nit('x', () => expect(b).toBe(1))\n",
                ),
            ],
            true,
        ),
        (
            "tsconfig-paths-of-files-that-it-includes",
            &[
                (
                    "vitest.config.mjs",
                    "export default { resolve: { tsconfigPaths: true } }\n",
                ),
                (
                    "tsconfig.json",
                    r#"{"compilerOptions":{"paths":{"thing":["./own.ts"]}},"include":["src"]}"#,
                ),
                ("own.ts", "export default 'own'\n"),
                (
                    "node_modules/thing/index.js",
                    "module.exports = 'package'\n",
                ),
                ("src/a.ts", "export { default } from 'thing'\n"),
                ("src/b.js", "export { default } from 'thing'\n"),
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'\nimport thing from 'thing'\nimport a from './src/a'\nimport b from './src/b.js'\nit('x', () => expect([thing, a, b]).toEqual(['package', 'own', 'package']))\n",
                ),
            ],
            true,
        ),
        (
            "glob-of-a-folder",
            &[
                ("m/a.js", "export default 1\n"),
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'\nit('x', () => expect((import.meta as any).glob('./m')).toEqual({}))\n",
                ),
            ],
            false,
        ),
        (
            "glob-that-ends-with-a-slash",
            &[
                ("m/a.js", "export default 1\n"),
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'\nit('x', () => expect(Object.keys((import.meta as any).glob('./m/*/'))).toEqual(['./m/a.js']))\n",
                ),
            ],
            true,
        ),
        (
            "file-by-its-whole-path",
            &[
                ("b.js", "export default 1\n"),
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'\nit('x', async () => {\n  const path = new URL('./b.js', import.meta.url).pathname\n  expect((await import(`/@fs${path}`)).default).toBe(1)\n})\n",
                ),
            ],
            true,
        ),
        (
            "conditions-of-a-child",
            &[
                ("vitest.config.mjs", "export default {}\n"),
                (
                    "node_modules/two-ways/package.json",
                    r#"{"name":"two-ways","exports":{"development":"./dev.js","default":"./other.js"}}"#,
                ),
                ("node_modules/two-ways/dev.js", "module.exports = 'dev'\n"),
                (
                    "node_modules/two-ways/other.js",
                    "module.exports = 'other'\n",
                ),
                ("child.cjs", "process.send(require('two-ways'))\n"),
                (
                    "a.test.ts",
                    "import { fork } from 'node:child_process'\nimport { expect, it } from 'vitest'\nit('x', async () => {\n  const said = await new Promise(done => fork('./child.cjs').on('message', done))\n  expect(said).toBe('dev')\n})\n",
                ),
            ],
            true,
        ),
        (
            "mock-by-import",
            &[
                (
                    "a.test.ts",
                    "import { expect, it, vi } from 'vitest'\nit('x', async () => {\n  vi.doMock(import('./b'), () => ({ b: 2 }))\n  expect((await import('./b')).b).toBe(2)\n  vi.doUnmock(import('./b'))\n})\n",
                ),
                ("b.ts", "export const b: number = 1\n"),
            ],
            true,
        ),
        (
            "address-in-a-dom",
            &[(
                "src/a.test.ts",
                "// @vitest-environment jsdom\nimport { expect, it } from 'vitest'\nit('x', () => expect(new URL('./a.png', import.meta.url).href).toBe('http://localhost:3000/src/a.png'))\n",
            )],
            true,
        ),
        (
            "process-send",
            &[(
                "a.test.ts",
                "import { expect, it } from 'vitest'\nit('x', () => new Promise<void>(done => { expect(process.send!('x', () => done())).toBe(true) }))\n",
            )],
            true,
        ),
        (
            "exported-hoisted",
            &[(
                "a.test.ts",
                "import { it, vi } from 'vitest'\nexport const a = vi.hoisted(() => 1)\nit('x', () => {})\n",
            )],
            false,
        ),
        (
            "jsx-in-js",
            &[(
                "a.test.js",
                "/** @jsxRuntime classic */\n/** @jsx h */\nimport { it } from 'vitest'\nconst h = () => 1\nit('x', () => { <p /> })\n",
            )],
            false,
        ),
    ];
    for (name, files, passes) in cases {
        // `resolve.tsconfigPaths` came with Vite 8.
        if vite_major() < 8 && name.starts_with("tsconfig-paths") {
            continue;
        }
        for (index, engine) in ENGINES.into_iter().enumerate() {
            let it = project(&format!("alike-{name}-{index}"), files);
            if !files.iter().any(|(file, _)| *file == "vitest.config.mjs") {
                it.write("vitest.config.mjs", "export default {}\n");
            }
            let output = milon(&it.0, &[engine]);
            let text = stdout(&output) + &stderr(&output);
            assert_eq!(
                output.status.code(),
                Some(u8::from(!passes).into()),
                "{engine} {name} {text}"
            );
            // Falling back would give the right answer too.
            assert!(!text.contains("own engine"), "{engine} {name} {text}");
        }
    }
}

#[test]
fn a_changed_env_file_of_a_project_is_read_again() {
    for (index, engine) in ENGINES.into_iter().enumerate() {
        let it = project(
            &format!("project-env-{index}"),
            &[
                (
                    "vitest.config.mjs",
                    "export default { test: { projects: ['packages/a'] } }\n",
                ),
                ("packages/a/package.json", r#"{"name":"a"}"#),
                ("packages/a/.env.test", "VITE_X=1\n"),
                (
                    "packages/a/a.test.ts",
                    "import { it } from 'vitest'\nit('x', () => { throw new Error(`is ${import.meta.env.VITE_X}`) })\n",
                ),
            ],
        );
        let run = || {
            let output = command(&it.0)
                .args([engine])
                // The config is kept only outside a CI.
                .env_remove("CI")
                .env("XDG_CACHE_HOME", it.path("cache"))
                .output()
                .unwrap();
            stdout(&output)
        };
        assert!(run().contains("is 1"), "{engine}");
        it.write("packages/a/.env.test", "VITE_X=2\n");
        assert!(run().contains("is 2"), "{engine}");
    }
}

/// `bunx --bun` puts Bun in the place of Node.js, and one cannot read the config that the other wrote.
#[cfg(unix)]
#[test]
fn another_program_called_node_reads_the_config_again() {
    use std::os::unix::fs::PermissionsExt;

    let it = project(
        "another-node",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { env: { READ_BY: process.env.NAME_OF_NODE } } }\n",
            ),
            (
                "a.test.ts",
                "import { expect, it } from 'vitest'\nit('x', () => expect(process.env.READ_BY).toBe(process.env.NAME_OF_NODE))\n",
            ),
        ],
    );
    let path = std::env::var("PATH").unwrap();
    for name in ["one", "two", "one"] {
        let folder = std::path::PathBuf::from(it.path(name));
        std::fs::create_dir_all(&folder).unwrap();
        let node = folder.join("node");
        if !node.exists() {
            let script = format!("#!/bin/sh\nPATH='{path}' NAME_OF_NODE={name} exec node \"$@\"\n");
            std::fs::write(&node, script).unwrap();
            std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let output = command(&it.0)
            .args(["--engine=native"])
            // The config is kept only outside a CI.
            .env_remove("CI")
            .env("XDG_CACHE_HOME", it.path("cache"))
            .env("PATH", format!("{}:{path}", folder.display()))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{name}\n{}", stdout(&output));
    }
}

/// Only the type tests need Vitest. Both engines count them for the parts in the same way.
#[test]
fn type_tests_run_next_to_the_native_engine() {
    let run = |engine: &str, args: &[&str]| {
        let output = milon("types", &[&[engine, "--json"], args].concat());
        let mut results = BTreeSet::new();
        for line in stdout(&output).lines() {
            let event: Value = serde_json::from_str(line).unwrap();
            let kind = event["type"].as_str().unwrap();
            if kind == "test_finished" {
                let test = &event["test"];
                let message = &test["errors"][0]["message"];
                results.insert(format!("{} {} {message}", event["file"], test["status"]));
            } else if kind == "run_finished" {
                results.insert(format!("{} {}", event["outcome"], event["errors"]));
            }
        }
        (output.status.code(), results, stdout(&output))
    };
    let [test, good, wrong] = ["src/double.test.ts", "good.test-d", "wrong.test-d.ts:5"];
    for (args, has_types) in [
        (&[][..], true),
        (&["-t", "gives a number"], true),
        (&["--shard=1/3"], false),
        (&["--shard=2/3"], true),
        (&["--shard=3/3"], true),
        (&["--bail=1"], true),
        (&[test], false),
        (&[good], true),
        (&[&format!("src/{wrong}")], true),
        (&["nothing"], false),
    ] {
        let [vitest, native] = ENGINES.map(|engine| run(engine, args));
        assert_eq!(native.0, vitest.0, "{args:?} {}", native.2);
        assert_eq!(native.1, vitest.1, "{args:?} {}", native.2);
        let said = native.2.contains("The type tests run with Vitest");
        assert_eq!(said, has_types, "{args:?} {}", native.2);
        // The project itself did not leave.
        assert!(!native.2.contains("This project"), "{args:?} {}", native.2);
    }
}

/// Vitest would prepare the setup a second time.
#[test]
fn type_tests_with_a_global_setup_stay_in_vitest() {
    let it = project(
        "types-setup",
        &[
            (
                "vitest.config.ts",
                "export default { test: { globalSetup: './setup.ts', typecheck: { enabled: true } } }",
            ),
            ("setup.ts", "export default () => {}"),
            (
                "a.test.ts",
                "import { it } from 'vitest'\nit('passes', () => {})\n",
            ),
        ],
    );
    let output = milon(&it.0, &["--engine=native"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("because of type tests"));
}

/// Found in the tests of NestJS. A plugin that can change every file makes Vite answer for all
/// imports, and it leaves some of them as they are written.
#[test]
fn names_that_vite_leaves_in_the_code_lead_where_vitest_goes() {
    for engine in ENGINES {
        let it = project(
            &format!("names{engine}"),
            &[
                (
                    "vitest.config.ts",
                    "export default {
  plugins: [{ name: 'mine', transform() {} }],
  test: { alias: { '@lib': './lib' } },
}",
                ),
                (
                    "node_modules/buffer/package.json",
                    r#"{ "name": "buffer", "version": "1.0.0", "main": "index.js" }"#,
                ),
                ("node_modules/buffer/index.js", "exports.old = true\n"),
                ("lib/index.ts", "export * from './error'\n"),
                ("lib/error.ts", "export class Missing extends Error {}\n"),
                (
                    "lib/find.ts",
                    "import { Missing } from '@lib'\nexport const find = () => { throw new Missing() }\n",
                ),
                (
                    "a.test.ts",
                    "import { isUtf8 } from 'buffer'
import { expect, it } from 'vitest'
import { find } from './lib/find'
import { Missing } from './lib/error'
it('uses the module of Node.js', () => expect(isUtf8(new Uint8Array())).toBe(true))
it('loads a file once', () => expect(find).toThrow(Missing))
it('also later', async () => expect((await import('@lib' + '/error')).Missing).toBe(Missing))
",
                ),
            ],
        );
        let output = milon(&it.0, &[engine]);
        let text = stdout(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
    }
}

#[test]
fn packages_named_as_external_are_loaded_by_node() {
    for engine in ENGINES {
        let it = project(
            &format!("external{engine}"),
            &[
                (
                    "vitest.config.ts",
                    "export default { test: { server: { deps: { external: ['raw', /old\\.js$/], inline: ['both'] } } } }",
                ),
                // Without `type`, Vitest would compile an ES module. Node.js finds out by itself.
                (
                    "node_modules/raw/package.json",
                    r#"{ "name": "raw", "version": "1.0.0", "main": "index.js" }"#,
                ),
                (
                    "node_modules/raw/index.js",
                    "export const compiled = import.meta.env !== undefined\n",
                ),
                (
                    "node_modules/both/package.json",
                    r#"{ "name": "both", "version": "1.0.0", "type": "module", "main": "index.js" }"#,
                ),
                (
                    "node_modules/both/index.js",
                    "export const compiled = import.meta.env !== undefined\n",
                ),
                (
                    "old.js",
                    "export const compiled = import.meta.env !== undefined\n",
                ),
                (
                    "a.test.ts",
                    "import { expect, it } from 'vitest'
import * as raw from 'raw'
import * as both from 'both'
import * as old from './old.js'
it('runs', () => expect([raw.compiled, both.compiled, old.compiled]).toEqual([false, true, false]))
",
                ),
            ],
        );
        let output = milon(&it.0, &[engine]);
        let text = stdout(&output) + &stderr(&output);
        assert_eq!(output.status.code(), Some(0), "{engine} {text}");
        assert!(!text.contains("own engine"), "{text}");
    }
}

/// Vite refuses these files for a DOM, also when the import never runs.
#[test]
fn a_missing_import_fails_the_file_only_with_a_dom() {
    let test = "import { it } from 'vitest'\nit('passes', () => {})\n";
    let missing = format!("{test}if (globalThis.never) import('./none')\n");
    let mocked = "import { it, vi } from 'vitest'\nvi.mock('./none', () => ({}))\nit('passes', () => import('./none'))\n";
    for engine in ENGINES {
        let it = project(
            &format!("missing{engine}"),
            &[
                ("vitest.config.ts", "export default {}"),
                ("node.test.ts", &missing),
                (
                    "dom.test.ts",
                    &format!("// @vitest-environment jsdom\n{missing}"),
                ),
                (
                    "mocked.test.ts",
                    &format!("// @vitest-environment jsdom\n{mocked}"),
                ),
                (
                    "fine.test.ts",
                    &format!("// @vitest-environment jsdom\n{test}"),
                ),
                (
                    "package.json",
                    r#"{ "name": "mine", "peerDependencies": { "extra": "*" }, "peerDependenciesMeta": { "extra": { "optional": true } } }"#,
                ),
                (
                    "src/optional.test.ts",
                    &format!(
                        "// @vitest-environment jsdom\n{test}if (globalThis.never) import('extra')\n"
                    ),
                ),
            ],
        );
        let output = milon(&it.0, &[engine]);
        let text = stdout(&output);
        assert!(
            text.contains("Files  2 failed, 3 passed"),
            "{engine} {text}"
        );
        for name in ["dom", "mocked"] {
            let error = format!(
                "Error: Failed to resolve import \"./none\" from \"{name}.test.ts\". Does the file exist?"
            );
            assert!(text.contains(&error), "{engine} {text}");
        }
    }
}

#[test]
fn files_of_the_public_folder_have_an_address() {
    // On Windows, Vitest itself takes the address for a path and fails.
    let engines = if cfg!(windows) {
        &ENGINES[1..]
    } else {
        &ENGINES
    };
    for engine in engines {
        for environment in ["node", "jsdom"] {
            let it = project(
                &format!("public{engine}-{environment}"),
                &[
                    (
                        "vitest.config.ts",
                        &format!("export default {{ test: {{ environment: '{environment}' }} }}"),
                    ),
                    ("public/img/logo.png", "x"),
                    (
                        "a.test.ts",
                        "import { expect, it } from 'vitest'
import logo from '/img/logo.png'
import same from './public/img/logo.png'
it('has its address', () => expect([logo, same]).toEqual(['/img/logo.png', '/public/img/logo.png']))
",
                    ),
                ],
            );
            let output = milon(&it.0, &[engine]);
            let text = stdout(&output);
            assert_eq!(output.status.code(), Some(0), "{engine} {text}");
        }
    }
}

/// Only a worker of Vitest has what `vitest/runtime` gives.
#[test]
fn a_package_that_needs_the_worker_of_vitest_moves_the_run_there() {
    let it = project(
        "runtime",
        &[
            ("vitest.config.ts", "export default {}"),
            (
                "node_modules/helper/package.json",
                r#"{ "name": "helper", "version": "1.0.0", "type": "module", "main": "index.js" }"#,
            ),
            (
                "node_modules/helper/index.js",
                "export * from 'vitest/runtime'\n",
            ),
            (
                "a.test.ts",
                "import { expect, it } from 'vitest'\nimport * as helper from 'helper'\nit('has it', () => expect(Object.keys(helper)).not.toEqual([]))\n",
            ),
        ],
    );
    let output = milon(&it.0, &["--engine=native"]);
    let said = stdout(&output) + &stderr(&output);
    // Vitest 4.1 has other names for it.
    if vitest_major() >= 5 {
        assert_eq!(output.status.code(), Some(0), "{said}");
        assert!(said.contains("because of vitest/runtime"), "{said}");
    }
}

/// `fork` gives them the flags of the process or thread.
#[test]
fn child_processes_get_the_conditions_of_the_project() {
    for engine in ENGINES {
        for pool in ["forks", "threads"] {
            let config = format!(
                "export default {{ ssr: {{ resolve: {{ conditions: ['mine', 'module', 'node'] }} }}, test: {{ pool: '{pool}' }} }}"
            );
            let it = project(
                &format!("conditions{engine}-{pool}"),
                &[
                    ("vitest.config.ts", &config),
                    ("child.cjs", "process.send(require('two'))\n"),
                    (
                        "node_modules/two/package.json",
                        r#"{ "name": "two", "version": "1.0.0", "exports": { "mine": "./mine.js", "default": "./other.js" } }"#,
                    ),
                    ("node_modules/two/mine.js", "module.exports = 'mine'\n"),
                    ("node_modules/two/other.js", "module.exports = 'other'\n"),
                    (
                        "a.test.ts",
                        "import { fork } from 'node:child_process'
import { expect, it } from 'vitest'
it('has them', async () => {
  const child = fork(new URL('./child.cjs', import.meta.url))
  expect(await new Promise(done => child.once('message', done))).toBe('mine')
})
",
                    ),
                ],
            );
            let output = milon(&it.0, &[engine]);
            let text = stdout(&output) + &stderr(&output);
            assert_eq!(output.status.code(), Some(0), "{engine} {pool} {text}");
        }
    }
}

/// Only Vitest knows which type tests a change reaches, so the native engine cannot count them.
#[test]
fn parts_of_a_change_keep_every_type_test() {
    let type_test = "import { expectTypeOf, it } from 'vitest'\nimport { a } from './a'\nit('x', () => expectTypeOf(a).toBeNumber())\n";
    let test = "import { it } from 'vitest'\nit('x', () => {})\n";
    let project = project(
        "changed-types",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { typecheck: { enabled: true } } }",
            ),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "strict": true, "module": "esnext", "moduleResolution": "bundler", "skipLibCheck": true, "types": [] } }"#,
            ),
            ("a.ts", "export const a = 1\n"),
            ("a.test.ts", &format!("import './a'\n{test}")),
            ("a.test-d.ts", type_test),
            ("b.test-d.ts", test),
            ("c.test.ts", test),
        ],
    );
    project.git(&["init", "--quiet", "--initial-branch=main"]);
    project.commit();
    project.write("a.ts", "export const a = 2\n");
    let [vitest, native] = ENGINES.map(|engine| {
        ["--shard=1/2", "--shard=2/2"].map(|part| project.run(&[engine, "--changed", part]).1)
    });
    assert_eq!(vitest, native);
    let all = vitest.concat();
    assert!(all.contains(&"a.test-d.ts".to_owned()), "{all:?}");
}
