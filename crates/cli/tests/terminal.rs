//! Runs milon in a real terminal: a pseudo terminal, which on Windows is ConPTY.

use std::{
    io::{Read, Write},
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/");
const SIZE: PtySize = PtySize {
    rows: 24,
    cols: 90,
    pixel_width: 0,
    pixel_height: 0,
};
const LARGE: PtySize = PtySize {
    rows: 32,
    cols: 110,
    ..SIZE
};

/// What was in the terminal before milon.
#[cfg(unix)]
const EARLIER: &str = "$ milon";

/// A project whose `globalSetup` leaves a file when its teardown ran to the end.
struct Project(PathBuf);

impl Project {
    fn new(name: &str, tests: &[(&str, &str)]) -> Self {
        let folder = PathBuf::from(format!("{FIXTURES}tmp-terminal-{name}"));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let setup = "import { writeFileSync } from 'node:fs'
export default () => async () => {
  await new Promise(done => setTimeout(done, 300))
  writeFileSync(new URL('./cleaned', import.meta.url), '')
}
";
        let config = "export default { test: { globalSetup: './setup.mjs' } }";
        for (file, text) in [("setup.mjs", setup), ("vitest.config.mjs", config)]
            .iter()
            .chain(tests)
        {
            std::fs::write(folder.join(file), text).unwrap();
        }
        Self(folder)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Terminal {
    child: Box<dyn Child + Send + Sync>,
    input: Arc<Mutex<Box<dyn Write + Send>>>,
    screen: Arc<Mutex<vt100::Parser>>,
    raw: Arc<Mutex<Vec<u8>>>,
    // Closing it would end the program.
    master: Box<dyn MasterPty + Send>,
}

impl Terminal {
    fn open(project: &Project, args: &[&str], size: PtySize) -> Self {
        let pair = native_pty_system().openpty(size).unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_milon"));
        command.args(args);
        command.arg("--root");
        command.arg(&project.0);
        command.cwd(&project.0);
        // On Windows it would take `PATH` from the registry, with another Node.js.
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            command.env(name, value);
        }
        // There, milon only prints.
        command.env_remove("CI");
        command.env("TERM", "xterm-256color");
        // A program that starts others without Ctrl-C, as some CIs do, passes that on to them.
        #[cfg(windows)]
        assert_ne!(
            unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) },
            0
        );
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut output = pair.master.try_clone_reader().unwrap();
        let input = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let [rows, columns] = [size.rows, size.cols].map(|it| it.try_into().unwrap());
        let screen = Arc::new(Mutex::new(vt100::Parser::new(rows, columns, 0)));
        #[cfg(unix)]
        screen
            .lock()
            .unwrap()
            .process(format!("{EARLIER}\r\n").as_bytes());
        let raw = Arc::new(Mutex::new(vec![]));
        let (answers, shown, heard) = (Arc::clone(&input), Arc::clone(&screen), Arc::clone(&raw));
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            let mut answered = 0;
            while let Ok(count @ 1..) = output.read(&mut bytes) {
                let (row, column) = {
                    let mut screen = shown.lock().unwrap();
                    screen.process(&bytes[..count]);
                    screen.screen().cursor_position()
                };
                let mut said = heard.lock().unwrap();
                said.extend_from_slice(&bytes[..count]);
                // What a terminal answers: where the cursor is, and what kind it is. A question
                // can come in two parts.
                while let Some(at) = said[answered..].iter().position(|it| *it == 0x1b) {
                    let question = &said[answered + at..];
                    let answer = if question.starts_with(b"\x1b[6n") {
                        format!("\x1b[{};{}R", row + 1, column + 1)
                    } else if question.starts_with(b"\x1b[c") {
                        "\x1b[?62;c".into()
                    } else if question.len() < 4 {
                        break;
                    } else {
                        String::new()
                    };
                    answered += at + 1;
                    let mut answers = answers.lock().unwrap();
                    let _ = answers.write_all(answer.as_bytes());
                    let _ = answers.flush();
                }
            }
        });
        Self {
            child,
            input,
            screen,
            raw,
            master: pair.master,
        }
    }

    fn press(&self, keys: &str) {
        let mut input = self.input.lock().unwrap();
        input.write_all(keys.as_bytes()).unwrap();
        input.flush().unwrap();
    }

    fn resize(&self, size: PtySize) {
        let mut screen = self.screen.lock().unwrap();
        let [rows, columns] = [size.rows, size.cols].map(|it| it.try_into().unwrap());
        screen.screen_mut().set_size(rows, columns);
        self.master.resize(size).unwrap();
    }

    fn text(&self) -> String {
        self.screen.lock().unwrap().screen().contents()
    }

    /// What to know when something did not come.
    fn state(&mut self) -> String {
        let raw = self.raw.lock().unwrap().escape_ascii().to_string();
        let ended = self.child.try_wait();
        format!("{}\nended: {ended:?}\nraw: {raw}", self.text())
    }

    fn wait_for(&mut self, text: &str) {
        self.wait_until(text, |shown| shown.contains(text));
    }

    fn wait_until(&mut self, what: &str, is_so: impl Fn(&str) -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        while !is_so(&self.text()) {
            assert!(Instant::now() < end, "no \"{what}\" in\n{}", self.state());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn exit_code(&mut self) -> u32 {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.exit_code();
            }
            assert!(Instant::now() < end, "milon did not end\n{}", self.state());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

const TESTS: &str = "import { expect, it } from 'vitest'
it('adds', () => expect(1 + 1).toBe(2))
it('breaks', () => expect(1).toBe(2))
";

#[test]
fn the_interface_opens_a_failure_and_leaves() {
    let project = Project::new("interface", &[("a.test.ts", TESTS), ("b.test.ts", TESTS)]);
    let mut terminal = Terminal::open(&project, &[], SIZE);
    terminal.wait_for("2 failed");
    terminal.wait_for("watching for changes");
    terminal.press("b.test");
    terminal.wait_for("› b.test");
    terminal.press("\r");
    terminal.wait_for("expected 1 to be 2");
    terminal.wait_for("esc back");
    terminal.press("\x1b");
    terminal.wait_for("› b.test");
    terminal.press("\x03");
    assert_eq!(terminal.exit_code(), 130);
    assert!(project.0.join("cleaned").exists(), "{}", terminal.text());
}

#[test]
fn a_large_terminal_shows_the_failure_next_to_the_list() {
    let project = Project::new("large", &[("a.test.ts", TESTS)]);
    let mut terminal = Terminal::open(&project, &[], LARGE);
    // Nobody pressed Enter.
    terminal.wait_for("expected 1 to be 2");
    terminal.wait_for("watching for changes");
    assert!(terminal.text().contains('│'), "{}", terminal.text());

    terminal.resize(SIZE);
    terminal.wait_until("the small view", |shown| {
        shown.contains("type to filter") && !shown.contains('│')
    });
    terminal.resize(LARGE);
    terminal.wait_until("the large view", |shown| {
        shown.contains("type to filter") && shown.contains('│')
    });

    let fixed = TESTS.replace("expect(1).toBe(2)", "expect(2).toBe(2)");
    std::fs::write(project.0.join("a.test.ts"), fixed).unwrap();
    terminal.wait_until("the fixed test", |shown| {
        shown.contains("passed") && !shown.contains("failed")
    });

    terminal.press("\x03");
    assert_eq!(terminal.exit_code(), 130);
    // The view is gone, and how it ended stays.
    terminal.wait_until("only the outcome", |shown| {
        shown.contains("passed") && !shown.contains("type to filter")
    });
}

/// Windows draws its own copy of the terminal, which does not know the earlier line.
#[cfg(unix)]
#[test]
fn a_narrower_terminal_keeps_what_was_there_before() {
    let project = Project::new("before", &[("a.test.ts", TESTS)]);
    for (from, to) in [(LARGE, SIZE), (LARGE, LARGE), (SIZE, LARGE)] {
        let mut terminal = Terminal::open(&project, &[], from);
        terminal.wait_for("watching for changes");
        terminal.resize(to);
        std::thread::sleep(Duration::from_millis(300));
        terminal.press("\x03");
        assert_eq!(terminal.exit_code(), 130);
        terminal.wait_until("the earlier line and the outcome", |shown| {
            let lines: Vec<_> = shown.trim_end().lines().collect();
            matches!(lines[..], [EARLIER, outcome] if outcome.contains("1 failed"))
        });
    }
}

#[test]
fn ctrl_c_ends_a_run_and_its_processes() {
    let test = "import { writeFileSync } from 'node:fs'
import { it } from 'vitest'
it('never ends', () => {
  writeFileSync(new URL('./pid', import.meta.url), `${process.pid}.`)
  return new Promise(() => {})
}, 0)
";
    let project = Project::new("ctrl-c", &[("a.test.ts", test)]);
    let mut terminal = Terminal::open(&project, &["run"], SIZE);
    let end = Instant::now() + Duration::from_secs(30);
    let pid = loop {
        let pid = std::fs::read_to_string(project.0.join("pid")).unwrap_or_default();
        if let Some(pid) = pid.strip_suffix('.') {
            break pid.to_owned();
        }
        assert!(Instant::now() < end, "no test\n{}", terminal.state());
        std::thread::sleep(Duration::from_millis(20));
    };
    terminal.press("\x03");
    assert_eq!(terminal.exit_code(), 130);
    assert!(project.0.join("cleaned").exists(), "{}", terminal.text());
    // Node.js asks in the same way on every system. The worker gets a moment to end.
    let gone = "let left = 50
const look = () => {
  try { process.kill(Number(process.argv[1]), 0) } catch { process.exit(0) }
  if (--left === 0) process.exit(1)
  setTimeout(look, 100)
}
look()";
    let status = Command::new("node").args(["-e", gone, &pid]).status();
    assert!(status.unwrap().success(), "the worker stayed behind");
}
