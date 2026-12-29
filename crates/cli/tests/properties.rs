//! Rules behind the bugs that milon had, checked with projects and orders made at random.
//! `docs/invariants.md` says which rule covers which bug.
//!
//! The same numbers come each time. `ROUNDS=50 cargo test --test properties` looks further.

use std::{
    collections::BTreeSet,
    path::PathBuf,
    process::{Command, Output},
};

use serde_json::Value;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/");

fn rounds(usual: u64) -> std::ops::Range<u64> {
    0..std::env::var("ROUNDS").map_or(usual, |it| it.parse().unwrap())
}

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % end
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

/// A folder in `fixtures`, where Node.js finds the packages. It goes away at the end.
struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Project {
    fn new(name: &str) -> Self {
        let folder = PathBuf::from(format!("{FIXTURES}tmp-property-{name}"));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn command(&self, cache: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_milon"));
        command
            .args(["run", "--root"])
            .arg(&self.0)
            // A CI keeps no config, and that is one of the things to check.
            .env_remove("CI")
            .env_remove("GITHUB_ACTIONS")
            .env("XDG_CACHE_HOME", self.0.join(cache));
        command
    }

    fn run(&self, cache: &str, args: &[&str]) -> Output {
        self.command(cache).args(args).output().unwrap()
    }
}

/// Every test with its result, and the exit code.
fn results(output: &Output) -> (Option<i32>, BTreeSet<String>) {
    let text = String::from_utf8_lossy(&output.stdout);
    let events = text.lines().map(|line| {
        serde_json::from_str::<Value>(line).unwrap_or_else(|_| panic!("not an event: {line}"))
    });
    let mut all = BTreeSet::new();
    for event in events {
        let path = &event["file"]["path"];
        match event["type"].as_str().unwrap() {
            "test_finished" => {
                let test = &event["test"];
                let error = &test["errors"][0]["message"];
                all.insert(format!(
                    "{path} {} {} {} {error}",
                    test["path"], test["status"], test["kind"]
                ));
            }
            "file_finished" => {
                let error = &event["errors"][0]["message"];
                all.insert(format!("{path} {} {error}", event["status"]));
            }
            _ => {}
        }
    }
    (output.status.code(), all)
}

/// Files with tests that pass, fail, are left out or wait, some of them in groups.
fn tests(random: &mut Random) -> String {
    let mut text = "import { describe, expect, it } from 'vitest'\n".to_owned();
    for at in 0..random.below(5) + 1 {
        let name = random.pick(&["adds", "Adds two", "a.b (c)", "café", "x"]);
        let test = match random.below(6) {
            0 => format!("it('{name} {at}', () => expect(1).toBe(2))"),
            1 => format!("it.skip('{name} {at}', () => {{}})"),
            2 => format!("it.todo('{name} {at}')"),
            3 => format!("it.fails('{name} {at}', () => expect(1).toBe(2))"),
            _ => format!("it('{name} {at}', () => expect(1).toBe(1))"),
        };
        text += &match random.below(3) {
            0 => format!("describe('group', () => {{ {test} }})\n"),
            _ => format!("{test}\n"),
        };
    }
    text
}

const NAMES: [&str; 7] = [
    "a.test.ts",
    "B.test.ts",
    "src/a.test.ts",
    "src/Cart.test.ts",
    "src/deep/cart.spec.ts",
    "é.test.ts",
    "(group)/[id].test.ts",
];

/// Bugs: lost failures and coverage in `milon merge`, and parts that counted twice.
#[test]
fn parts_put_together_say_the_same_as_one_run() {
    for round in rounds(4) {
        let mut random = Random::new(round + 1);
        let it = Project::new(&format!("merge-{round}"));
        for name in NAMES.iter().take(random.below(6) + 2) {
            it.write(name, &tests(&mut random));
        }
        let count = random.below(4) + 1;
        let whole = it.0.join("whole.xml");
        let whole_run = it.run("cache", &["--junit", whole.to_str().unwrap()]);
        let parts = it.0.join("parts");
        for index in 1..=count {
            let shard = format!("{index}/{count}");
            it.run(
                "cache",
                &["--shard", &shard, "--save", parts.to_str().unwrap()],
            );
        }
        let merged = it.0.join("merged.xml");
        let merge = Command::new(env!("CARGO_BIN_EXE_milon"))
            .arg("merge")
            .arg(&parts)
            .arg("--junit")
            .arg(&merged)
            .arg("--root")
            .arg(&it.0)
            .output()
            .unwrap();
        // Only the times differ.
        let read = |path| {
            let text = std::fs::read_to_string(path).unwrap();
            let pieces: Vec<_> = text.split('"').collect();
            let mut kept = String::new();
            for at in 0..pieces.len() {
                let is_time = at > 0 && pieces[at - 1].trim_end().ends_with(" time=")
                    || at > 0 && pieces[at - 1].ends_with(" timestamp=");
                kept += if is_time { "-" } else { pieces[at] };
                kept.push('"');
            }
            kept
        };
        assert_eq!(read(&whole), read(&merged), "round {round}, {count} parts");
        assert_eq!(
            whole_run.status.code(),
            merge.status.code(),
            "round {round}"
        );
    }
}

/// Bugs: filters that looked at the case, `\` in them, groups in names, and flags of Vitest.
#[test]
fn any_choice_runs_the_same_tests_in_both_engines() {
    let it = Project::new("choice");
    let mut random = Random::new(7);
    for name in NAMES {
        it.write(name, &tests(&mut random));
    }
    for round in rounds(10) {
        let mut random = Random::new(round + 100);
        let mut args = vec!["--json".to_owned()];
        for _ in 0..random.below(3) {
            let filters = [
                "a",
                "CART",
                "src",
                "src/",
                "./src/a",
                "é",
                "(group)",
                "[id]",
                "deep/cart",
                ".spec",
                "nothing",
            ];
            args.push(random.pick(&filters).into());
        }
        if random.below(2) == 0 {
            let pattern = random.pick(&["adds", "group Adds", "^x", "\\(c\\)", "two 1$", "é"]);
            args.extend(["-t".into(), pattern.into()]);
        }
        if random.below(3) == 0 {
            let count = random.below(4) + 1;
            args.push(format!("--shard={}/{count}", random.below(count) + 1));
        }
        if random.below(3) == 0 {
            args.push("--pass-with-no-tests".into());
        }
        let [vitest, native] = ["--engine=vitest", "--engine=native"].map(|engine| {
            let mut args: Vec<_> = args.iter().map(String::as_str).collect();
            args.push(engine);
            results(&it.run("cache", &args))
        });
        assert_eq!(vitest, native, "round {round}: {args:?}");
    }
}

/// Bugs: packages and files that arrived later, changed scripts, and configs that stayed in use.
#[test]
fn a_used_cache_says_the_same_as_a_new_one() {
    for round in rounds(2) {
        let mut random = Random::new(round + 30);
        let it = Project::new(&format!("cache-{round}"));
        it.write("vitest.config.mjs", "export default {}\n");
        it.write("package.json", "{ \"type\": \"module\" }\n");
        it.write("value.ts", "export const value = 0\n");
        it.write("extra.ts", "export default 'first'\n");
        let uses = "import { expect, it } from 'vitest'\nimport { value } from './value'\nimport * as extra from './extra'\nit('x', () => expect([value, extra.default, import.meta.env.MODE, typeof __ONE__ === 'undefined' ? 'none' : __ONE__]).toEqual([]))\n";
        for file in ["a", "b"] {
            it.write(&format!("{file}.test.ts"), uses);
        }
        let mut done = vec![];
        let mut answers = BTreeSet::new();
        for step in 0..7 {
            let number = random.below(9);
            let (what, text) = match random.below(8) {
                0 => ("value.ts", format!("export const value = {number}\n")),
                1 => ("extra.ts", format!("export default {number}\n")),
                2 => (
                    "extra/index.ts",
                    format!("export default 'folder {number}'\n"),
                ),
                3 => ("extra.ts", String::new()),
                4 => (
                    "vitest.config.mjs",
                    format!("export default {{ define: {{ __ONE__: '{number}' }} }}\n"),
                ),
                5 => (
                    "vite.config.ts",
                    format!(
                        "export default {{ mode: 'mode{number}', define: {{ __ONE__: '1' }} }}\n"
                    ),
                ),
                6 => ("c.test.ts", uses.replace("'x'", &format!("'c{number}'"))),
                _ => (
                    "node_modules/extra/index.js",
                    format!("export default 'package {number}'\n"),
                ),
            };
            if text.is_empty() {
                let _ = std::fs::remove_file(it.0.join(what));
            } else {
                it.write(what, &text);
            }
            done.push(format!("{what} = {text:?}"));
            if what.starts_with("node_modules") {
                it.write(
                    "node_modules/extra/package.json",
                    "{ \"name\": \"extra\", \"type\": \"module\", \"main\": \"index.js\" }\n",
                );
            }
            let used = results(&it.run("used", &["--json"]));
            let new = results(&it.run(&format!("new-{step}"), &["--json"]));
            assert_eq!(used, new, "round {round}, after {done:#?}");
            answers.insert(new.1);
        }
        // Else the changes would change nothing, and this would check nothing.
        assert!(answers.len() > 2, "round {round}: {answers:#?}");
    }
}

/// Bugs: a second file in the same process whose imports nobody noted, and snapshots in files.
#[test]
fn since_last_run_leaves_out_no_test_that_would_fail() {
    for round in rounds(2) {
        let mut random = Random::new(round + 60);
        let it = Project::new(&format!("since-{round}"));
        let config = "export default { test: { maxWorkers: 2, setupFiles: './setup.ts', globalSetup: './global.mjs' } }\n";
        it.write("vitest.config.mjs", config);
        it.write("setup.ts", "globalThis.limit = 5\n");
        it.write(
            "global.mjs",
            "export default ({ provide }) => provide('limit', 5)\n",
        );
        for file in [
            "static",
            "nested",
            "late",
            "mocked",
            "__mocks__/mocked",
            "needed",
        ] {
            let end = if file == "needed" { "cjs" } else { "ts" };
            let code = if file == "needed" {
                "exports.n = 1"
            } else {
                "export const n = 1"
            };
            it.write(&format!("{file}.{end}"), code);
        }
        it.write("static.ts", "export * from './nested'\n");
        it.write("data.json", "{ \"n\": 1 }");
        it.write("out.txt", "1");
        let ways = [
            "(await import('./static')).n",
            "(await import([process.cwd(), 'late.ts'].join('/'))).n",
            "(vi.mock('./mocked'), (await import('./mocked')).n)",
            "createRequire(import.meta.url)('./needed.cjs').n",
            "(await import('./data.json')).default.n",
            "Object.keys(import.meta.glob('./pages/*.ts')).length",
            "Number(await expect('1').toMatchFileSnapshot('./out.txt') ?? 1)",
        ];
        for (at, way) in ways.iter().enumerate() {
            // Two of each, for one process that meets the same code again.
            for copy in 0..2 {
                it.write(
                    &format!("{at}-{copy}.test.ts"),
                    &format!("import {{ createRequire }} from 'node:module'\nimport {{ expect, inject, it, vi }} from 'vitest'\nit('x', async () => {{ const n = {way}; expect(n).toBeLessThan(globalThis.limit); expect(n).toBeLessThan(inject('limit')) }})\n"),
                );
            }
        }
        let mut done = vec![];
        let (mut left_out, mut failed) = (0, 0);
        for _ in 0..12 {
            let n = random.below(8);
            let (what, text) = match random.below(12) {
                0 => ("nested.ts", format!("export const n = {n}\n")),
                1 => ("late.ts", format!("export const n = {n}\n")),
                2 => ("mocked.ts", format!("export const n = {n}\n")),
                3 => ("__mocks__/mocked.ts", format!("export const n = {n}\n")),
                4 => ("needed.cjs", format!("exports.n = {n}\n")),
                5 => ("data.json", format!("{{ \"n\": {n} }}")),
                6 => ("setup.ts", format!("globalThis.limit = {}\n", n + 1)),
                7 => (
                    "global.mjs",
                    format!(
                        "export default ({{ provide }}) => provide('limit', {})\n",
                        n + 1
                    ),
                ),
                8 => ("out.txt", (n % 2).to_string()),
                9 => ("static.ts", "export const n = 9\n".into()),
                10 => ("static.ts", "export * from './nested'\n".into()),
                _ => {
                    for page in 0..8 {
                        let path = it.0.join(format!("pages/{page}.ts"));
                        let _ = std::fs::remove_file(path);
                    }
                    for page in 0..n {
                        it.write(&format!("pages/{page}.ts"), "export default 1\n");
                    }
                    ("notes.txt", n.to_string())
                }
            };
            it.write(what, &text);
            done.push(format!("{what} = {text:?}"));
            let (_, since) = results(&it.run("used", &["--json", "--since-last-run"]));
            // Another cache, so that it says nothing to the next one.
            let (_, all) = results(&it.run("whole", &["--json"]));
            assert!(since.is_subset(&all), "round {round}, after {done:#?}");
            let broken = all
                .difference(&since)
                .filter(|it| it.contains("\"failed\""));
            let broken: Vec<_> = broken.collect();
            assert!(
                broken.is_empty(),
                "round {round}: {broken:#?} after {done:#?}"
            );
            left_out += all.len() - since.len();
            failed += all.iter().filter(|it| it.contains("\"failed\"")).count();
        }
        // Else this would check nothing.
        assert!(left_out > 20 && failed > 5, "{left_out} {failed} {done:#?}");
    }
}

/// Bugs: a Ctrl-C that got lost between two loops, and processes that stayed.
#[cfg(unix)]
#[test]
fn a_ctrl_c_at_any_moment_ends_everything() {
    use std::{
        os::unix::process::ExitStatusExt,
        process::Stdio,
        time::{Duration, Instant},
    };

    let it = Project::new("ctrl-c");
    it.write(
        "vitest.config.mjs",
        "export default { test: { globalSetup: './setup.mjs' } }\n",
    );
    it.write("setup.mjs", "export default () => () => {}\n");
    for file in ["a", "b", "c"] {
        it.write(
            &format!("{file}.test.ts"),
            "import { it } from 'vitest'\nit('waits', async () => { await new Promise(done => setTimeout(done, 150)) })\n",
        );
    }
    it.run("cache", &[]);
    for round in rounds(14) {
        let mark = format!("ctrl-c-{}-{round}", std::process::id());
        let mut child = it
            .command("cache")
            .env("MILON_PROPERTY", &mark)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // From before the first process of Node.js to after the last test.
        std::thread::sleep(Duration::from_millis(20 + round * 37 % 520));
        let sent = Instant::now();
        let id = child.id().to_string();
        let was_running = child.try_wait().unwrap().is_none();
        Command::new("kill")
            .args(["-INT", &id])
            .stderr(Stdio::null())
            .status()
            .unwrap();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if sent.elapsed() > Duration::from_secs(8) {
                Command::new("kill").args(["-TERM", &id]).status().unwrap();
                panic!("round {round}: milon did not end");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // It can have finished by itself in between, or not listen yet, and then the signal ends it.
        let interrupted = status.code() == Some(130) || status.signal() == Some(2);
        let ended = status.code() == Some(0) || (was_running && interrupted);
        assert!(ended, "round {round}: {status}");
        #[cfg(target_os = "linux")]
        {
            let is_left = || {
                std::fs::read_dir("/proc")
                    .unwrap()
                    .flatten()
                    .any(|process| {
                        let variables =
                            std::fs::read(process.path().join("environ")).unwrap_or_default();
                        String::from_utf8_lossy(&variables).contains(&mark)
                    })
            };
            // On a busy machine, a process that just started needs a moment to end.
            let ended = Instant::now();
            while is_left() {
                let waited = ended.elapsed();
                assert!(
                    waited < Duration::from_secs(3),
                    "round {round}: a process stayed"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
