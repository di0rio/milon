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
        check(&["--changed", "b.test"], &[], nothing);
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
            r#"<testsuite name="src/pass.test.ts" tests="3" failures="0" errors="0" skipped="1""#,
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
        folder.unwrap().path().join("config.json").is_file()
    };
    let token = ("VITE_TOKEN", "secret");
    assert!(kept(&[token]));
    // Also takes away the one that was there.
    assert!(!kept(&[("CI", "1"), token]));
    assert!(!kept(&[("CI", "1")]));
    std::fs::remove_dir_all(&cache).unwrap();
}

/// `fixtures/parity` is full of traps: mocks, snapshots, state left behind by another file,
/// errors of every kind.
#[test]
fn native_engine_agrees_with_vitest() {
    let results = |engine| {
        let output = milon("parity", &[engine, "--json"]);
        let mut results = BTreeSet::new();
        for line in stdout(&output).lines() {
            let event: Value = serde_json::from_str(line).unwrap();
            match event["type"].as_str().unwrap() {
                "test_finished" => {
                    let test = &event["test"];
                    let messages: Vec<_> = test["errors"]
                        .as_array()
                        .unwrap()
                        .iter()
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
    for fixture in ["isolation", "isolation-vitest"] {
        let output = milon(fixture, &["--engine=native"]);
        assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    }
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
        r#"{ "name": "vitest", "type": "module", "exports": { "./node": "./node.js" } }"#,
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
        assert!(text.contains("Tests  3 passed"), "{engine} {text}");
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
    let config =
        "export default { oxc: { jsx: { runtime: 'automatic', importSource: './src/jsx' } } }";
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

    let mut child = command("stuck-teardown")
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
    assert_eq!(child.wait().unwrap().code(), Some(130));
    assert!(started.elapsed() < Duration::from_secs(5));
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
        assert_eq!(stderr(&output), "");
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
fn wait_for_debugger(fixture: &str) -> String {
    // The port is free again when the listener is gone.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut child = command(fixture)
        .args(["--engine=native", &format!("--inspect-brk={address}")])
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
    let said = wait_for_debugger(&it.0);
    assert!(said.starts_with("Debugger listening on"), "{said}");
    // Two engines would open the same port.
    it.write(
        "vitest.config.mjs",
        "export default { test: { projects: [true, false].map(isolate => ({ test: { name: `${isolate}`, isolate } })) } }",
    );
    let said = wait_for_debugger(&it.0);
    assert!(said.contains("This project runs with Vitest's"), "{said}");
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
    let package = std::fs::read_to_string(format!("{FIXTURES}node_modules/vitest/package.json"));
    let package: Value = serde_json::from_str(&package.unwrap()).unwrap();
    let major = package["version"]
        .as_str()
        .unwrap()
        .split('.')
        .next()
        .unwrap();
    // Older ones have no lock.
    if major.parse::<u32>().unwrap() < 5 {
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
        let start = "error: Vitest could not start:";
        assert_eq!(errors.matches(start).count(), 1, "{name} {errors}");
        assert_eq!(text.matches(said).count(), 1, "{name} {text}");
    }
}
