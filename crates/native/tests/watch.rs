//! Watches a real project. Needs `npm ci` in `fixtures`.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use milon_native::{Handle, Output};
use milon_protocol::{Command, Event, Outcome, Settings};

/// The next run: how it ended and the files in it.
async fn next(engine: &mut Handle) -> (Outcome, Vec<String>) {
    let mut files = vec![];
    let finished = async {
        loop {
            match engine.outputs.recv().await.expect("the engine is alive") {
                Output::Event(Event::RunFinished { outcome, .. }) => return outcome,
                Output::Event(Event::FileFinished { file, .. }) => files.push(file.path),
                Output::Unsupported(reason) => panic!("{reason}"),
                _ => {}
            }
        }
    };
    let outcome = tokio::time::timeout(Duration::from_secs(30), finished)
        .await
        .expect("the change starts a run");
    files.sort();
    (outcome, files)
}

async fn outcome(engine: &mut Handle) -> Outcome {
    next(engine).await.0
}

fn watching() -> Settings {
    Settings {
        watch: true,
        ..Settings::default()
    }
}

fn run(filters: &[&str]) -> Command {
    Command::Run {
        files: vec![],
        filters: filters.iter().map(|&it| it.to_owned()).collect(),
        changed: None,
        name_pattern: None,
        update: false,
    }
}

/// A project that lives as long as its test. In `fixtures`, where Vitest is installed.
struct Project(PathBuf);

impl Project {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let project = Self(root.join(format!("tmp-{name}")));
        let _ = fs::remove_dir_all(&project.0);
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const PASSES: &str = "import { it } from 'vitest'\nit('passes', () => {})\n";
const READS_N: &str = "import { expect, it } from 'vitest'\nimport { n } from './n'\nit('is one', () => expect(n).toBe(1))\n";

/// Long enough for a change to be noticed, when nothing is expected to run.
const NOTICED: Duration = Duration::from_millis(500);

/// Nothing imports the new file by name, so only the glob connects it to the test.
#[tokio::test]
async fn a_new_file_runs_the_tests_whose_glob_lists_it() {
    struct Page<'a>(&'a Path);
    impl Drop for Page<'_> {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0);
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/watch");
    let path = root.join("pages/two.ts");
    let page = Page(&path);
    let _ = fs::remove_file(&path);

    let mut engine = milon_native::start(&root, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    fs::write(&path, "export default 2\n").unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Failed);
    drop(page);
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
}

#[tokio::test]
async fn a_file_that_no_test_loads_does_not_end_the_watch() {
    let project = Project::new(
        "unrelated",
        &[
            ("vitest.config.mjs", "export default {}\n"),
            ("a.test.ts", READS_N),
            ("n.ts", "export const n = 1\n"),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    project.write("notes.txt", "hi\n");
    tokio::time::sleep(NOTICED).await;
    project.write("n.ts", "export const n = 2\n");
    assert_eq!(outcome(&mut engine).await, Outcome::Failed);
}

#[tokio::test]
async fn a_changed_config_decides_what_runs() {
    let config =
        |projects: &str| format!("export default {{ test: {{ projects: [{projects}] }} }}\n");
    let project_of =
        |name: &str| format!("{{ test: {{ name: '{name}', include: ['{name}.test.ts'] }} }},");
    let (a, b) = (project_of("a"), project_of("b"));
    let project = Project::new(
        "config",
        &[
            ("vitest.config.mjs", &config(&a)),
            ("a.test.ts", PASSES),
            ("b.test.ts", PASSES),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    // A filter keeps the files of earlier runs.
    engine.commands.send(run(&["test"])).unwrap();
    assert_eq!(next(&mut engine).await.1, ["a.test.ts"]);
    project.write("vitest.config.mjs", &config(&format!("{a}{b}")));
    assert_eq!(next(&mut engine).await.1, ["a.test.ts", "b.test.ts"]);
    project.write("vitest.config.mjs", &config(&b));
    assert_eq!(next(&mut engine).await.1, ["b.test.ts"]);
}

#[tokio::test]
async fn a_config_saved_halfway_waits_for_the_next_save() {
    let project = Project::new(
        "halfway",
        &[
            ("vitest.config.mjs", "export default {}\n"),
            ("a.test.ts", READS_N),
            ("n.ts", "export const n = 1\n"),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    project.write("vitest.config.mjs", "export default { test: {\n");
    let warned = async {
        while !matches!(
            engine.outputs.recv().await.expect("the engine is alive"),
            Output::Event(Event::Warning { message }) if message.contains("keeps the old config")
        ) {}
    };
    tokio::time::timeout(Duration::from_secs(30), warned)
        .await
        .expect("milon says that the config is broken");
    // Both at once, as when an editor saves everything.
    project.write(
        "vitest.config.mjs",
        "export { default } from './shared.mjs'\n",
    );
    project.write("n.ts", "export const n = 2\n");
    assert_eq!(outcome(&mut engine).await, Outcome::Failed);
    project.write("n.ts", "export const n = 1\n");
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    project.write(
        "shared.mjs",
        "export default { test: { include: ['none'] } }\n",
    );
    assert_eq!(next(&mut engine).await, (Outcome::Failed, vec![]));
    // No test is known now, and the config must still count.
    project.write("shared.mjs", "export default {}\n");
    assert_eq!(next(&mut engine).await.1, ["a.test.ts"]);
}

#[tokio::test]
async fn a_new_test_runs_under_a_filter_with_a_dot() {
    let project = Project::new(
        "filter",
        &[
            ("vitest.config.mjs", "export default {}\n"),
            ("src/a.test.ts", PASSES),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&["./src"])).unwrap();
    assert_eq!(next(&mut engine).await.1, ["src/a.test.ts"]);
    project.write("src/b.test.ts", PASSES);
    assert_eq!(next(&mut engine).await.1, ["src/b.test.ts"]);
}

/// Windows says that the folder changed too, which is not a reason to run what is in it.
#[tokio::test]
async fn a_new_file_does_not_run_its_whole_folder() {
    let project = Project::new(
        "folder",
        &[
            ("vitest.config.mjs", "export default {}\n"),
            ("src/a.test.ts", PASSES),
            ("src/b.test.ts", READS_N),
            ("src/n.ts", "export const n = 1\n"),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(next(&mut engine).await.1.len(), 2);
    tokio::time::sleep(NOTICED).await;
    project.write("src/notes.txt", "hi\n");
    tokio::time::sleep(NOTICED).await;
    project.write("src/n.ts", "export const n = 1 // same\n");
    assert_eq!(next(&mut engine).await.1, ["src/b.test.ts"]);
}

#[tokio::test]
async fn a_folder_that_comes_back_is_watched_again() {
    let project = Project::new(
        "comes-back",
        &[
            ("vitest.config.mjs", "export default {}\n"),
            ("a.test.ts", PASSES),
            ("src/b.test.ts", PASSES),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(next(&mut engine).await.1.len(), 2);
    fs::remove_dir_all(project.0.join("src")).unwrap();
    tokio::time::sleep(NOTICED).await;
    for text in [
        PASSES,
        "import { it } from 'vitest'\nit('is new', () => {})\n",
    ] {
        project.write("src/b.test.ts", text);
        assert_eq!(next(&mut engine).await.1, ["src/b.test.ts"]);
        tokio::time::sleep(NOTICED).await;
    }
}

#[tokio::test]
async fn bail_does_not_reach_the_next_run() {
    let fails = "import { it } from 'vitest'\nit('fails', () => { throw new Error('no') })\nit('comes after', () => {})\n";
    let project = Project::new(
        "bail",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { maxWorkers: 1 } }\n",
            ),
            ("a.test.ts", fails),
            ("b.test.ts", fails),
        ],
    );
    let settings = Settings {
        bail: Some(1),
        ..watching()
    };
    let mut engine = milon_native::start(&project.0, settings);
    engine.commands.send(run(&[])).unwrap();
    let (outcome, files) = next(&mut engine).await;
    assert_eq!((outcome, files.len()), (Outcome::Failed, 1));
    // The same process runs it again.
    project.write(&files[0], PASSES);
    assert_eq!(next(&mut engine).await, (Outcome::Passed, files));
}

/// A component can take its types from a file that is gone from the compiled code.
#[tokio::test]
async fn a_file_that_only_a_plugin_reads_runs_its_tests() {
    let config = "import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
export default { plugins: [{ name: 'mine', transform(code, id) {
  if (!id.endsWith('.list')) return
  const [, from] = /from '(.+)'/.exec(code)
  return 'export const n = ' + readFileSync(resolve(dirname(id), from), 'utf8')
} }] }
";
    let project = Project::new(
        "plugin",
        &[
            ("vitest.config.mjs", config),
            ("a.test.ts", &READS_N.replace("./n", "./n.list")),
            ("b.test.ts", PASSES),
            ("n.list", "from './value.ts'"),
            ("value.ts", "1"),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    project.write("value.ts", "2");
    let expected = (Outcome::Failed, vec!["a.test.ts".to_owned()]);
    assert_eq!(next(&mut engine).await, expected);
}

/// The process of Vite and the workers end, although the plugin never answers.
#[cfg(unix)]
#[tokio::test]
async fn a_plugin_that_never_ends_does_not_outlive_milon() {
    let config = "import { writeFileSync } from 'node:fs'
export default { plugins: [{ name: 'stuck', transform() {
  writeFileSync('pid.txt', String(process.pid))
  for (;;) {}
} }] }
";
    let project = Project::new(
        "stuck",
        &[("vitest.config.mjs", config), ("a.test.ts", PASSES)],
    );
    let engine = milon_native::start(&project.0, Settings::default());
    engine.commands.send(run(&[])).unwrap();
    let mut pid = None;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let text = fs::read_to_string(project.0.join("pid.txt"));
        pid = text.ok().and_then(|text| text.parse().ok());
        if pid.is_some() {
            break;
        }
    }
    let pid = nix::unistd::Pid::from_raw(pid.expect("the plugin runs"));
    drop(engine);
    assert!(nix::sys::signal::kill(pid, None).is_err());
}

#[tokio::test]
async fn a_file_that_decides_everything_runs_every_test() {
    let config =
        "export default { test: { forceRerunTriggers: ['**/package.json', '**/data/*.txt'] } }\n";
    let project = Project::new(
        "triggers",
        &[
            ("vitest.config.mjs", config),
            ("package.json", "{}\n"),
            ("data/a.txt", "1\n"),
            ("a.test.ts", PASSES),
            ("b.test.ts", PASSES),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    for file in ["package.json", "data/a.txt"] {
        project.write(file, "{ }\n");
        let files = next(&mut engine).await.1;
        assert_eq!(files, ["a.test.ts", "b.test.ts"], "{file}");
    }
}

/// Only Vitest can call the functions of `watchTriggerPatterns`.
#[tokio::test]
async fn a_config_that_chooses_the_tests_of_a_change_needs_vitest() {
    let config = "export default { test: { watchTriggerPatterns: [{ pattern: /x/, testsToRun: () => 'a.test.ts' }] } }\n";
    let project = Project::new(
        "trigger-patterns",
        &[("vitest.config.mjs", config), ("a.test.ts", PASSES)],
    );
    let mut engine = milon_native::start(&project.0, watching());
    let _ = engine.commands.send(run(&[]));
    let reason = async {
        loop {
            match engine.outputs.recv().await {
                Some(Output::Unsupported(reason)) => return reason,
                Some(_) => {}
                None => panic!("the engine ended"),
            }
        }
    };
    let reason = tokio::time::timeout(Duration::from_secs(30), reason).await;
    assert_eq!(reason.unwrap(), "watchTriggerPatterns");
}

/// Both run in one process, which has the code already when the second one asks for it.
#[tokio::test]
async fn a_change_reaches_every_file_that_imports_it_at_run_time() {
    let test = "import { expect, it } from 'vitest'
it('x', async () => expect((await import([process.cwd(), 'late.ts'].join('/'))).n).toBe(1))
";
    let project = Project::new(
        "late",
        &[
            (
                "vitest.config.mjs",
                "export default { test: { maxWorkers: 1 } }\n",
            ),
            ("a.test.ts", test),
            ("b.test.ts", test),
            ("late.ts", "export const n = 1\n"),
        ],
    );
    let mut engine = milon_native::start(&project.0, watching());
    engine.commands.send(run(&[])).unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    project.write("late.ts", "export const n = 2\n");
    assert_eq!(next(&mut engine).await.1, ["a.test.ts", "b.test.ts"]);
}
