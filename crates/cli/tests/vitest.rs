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
        assert!(started.elapsed() < Duration::from_secs(15), "{engine}");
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
        assert!(stdout(&output).contains("thrown too late"), "{engine}");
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

#[test]
fn settings_the_native_engine_does_not_read_fall_back() {
    let output = milon("blocked", &["--engine=native", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("Babel plugins in @vitejs/plugin-react"),
        "{}",
        stdout(&output)
    );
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
