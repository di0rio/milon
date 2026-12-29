//! Runs an engine process and speaks the protocol with it.

use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use milon_protocol::{
    Command, Event, FileId, Outcome, PROTOCOL_VERSION, Settings, Stream, UnhandledError,
    decode_event,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin},
    sync::mpsc,
    time::{Instant, timeout_at},
};

use milon_native::Left;
pub use milon_native::{merge_coverage, real_path};

/// Embedded so milon stays a single binary with nothing to install in the project.
const VITEST_ADAPTER: &str = concat!(
    include_str!("../../native/src/reports.mjs"),
    include_str!("vitest_adapter.mjs")
);

/// Results must never be dropped. When the reader falls behind, this bound makes the
/// engine wait instead of letting memory grow.
const EVENT_BUFFER: usize = 1024;

/// How long to wait for output that is still in the pipes of a dead engine. A process
/// that left the group can hold them open forever.
const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// Which code runs the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// milon's own engine. Falls back to Vitest when the project needs something it lacks.
    Native,
    Vitest,
}

pub struct Engine {
    inner: Inner,
    /// Runs the projects that the native engine cannot, next to it.
    side: Option<Side>,
    /// Comes before what the engine says.
    pending: Option<Event>,
    /// No other engine has to take over any more.
    leaving: bool,
}

type Ended = (Outcome, f64, Vec<UnhandledError>);

/// Vitest with some of the projects or with the type tests. Whoever reads the events sees a
/// single run.
struct Side {
    process: Box<Process>,
    projects: Vec<String>,
    /// The files that ran there, to find the type tests again.
    files: BTreeSet<FileId>,
    gone: bool,
    /// How many runs the native engine and this one still have to finish.
    owed: [usize; 2],
    /// Whether each of them said that a run started, and not yet that it ended.
    running: [bool; 2],
    /// Whether some file runs in the current run, in each of them.
    has_files: [bool; 2],
    /// The run that both work on was announced.
    open: bool,
    /// Which one ended first, whether it only failed because it had no file, and what it said.
    ended: Option<(usize, bool, Ended)>,
}

impl Side {
    /// `None` when there is nothing to tell yet. `from` is 0 for the native engine.
    fn merge(&mut self, from: usize, event: Event) -> Option<Event> {
        if let (1, Event::RunStarted { files, .. }) = (from, &event) {
            self.files.extend(files.iter().cloned());
        }
        match event {
            Event::Ready { .. } if from == 1 => None,
            Event::RunStarted {
                files, complete, ..
            } => {
                // The compiler of the type tests starts runs by itself. An order that ends one
                // gets a single end for both.
                if std::mem::replace(&mut self.running[from], true) && self.owed[from] > 1 {
                    self.owed[from] -= 1;
                }
                // Nobody asked for it, so a file changed.
                if self.owed[from] == 0 {
                    self.owed[from] = 1;
                    self.open &= self.owed[1 - from] > 0;
                }
                let joins = std::mem::replace(&mut self.open, true);
                if !joins {
                    self.has_files = [false; 2];
                    self.ended = None;
                }
                self.has_files[from] = !files.is_empty();
                Some(Event::RunStarted {
                    files,
                    complete,
                    joins,
                })
            }
            Event::RunFinished {
                outcome,
                duration_ms,
                errors,
            } => {
                self.running[from] = false;
                self.owed[from] = self.owed[from].saturating_sub(1);
                let empty = |outcome, had_files: bool, errors: &[_]| {
                    outcome == Outcome::Failed && !had_files && errors.is_empty()
                };
                let mut found_none = empty(outcome, self.has_files[from], &errors);
                // The compiler of the type tests can start again, and then only its last word counts.
                let other = self.ended.take().filter(|(other, ..)| *other != from);
                let all = match other {
                    None => (outcome, duration_ms, errors),
                    Some((_, other_found_none, (other, time, mut others))) => {
                        others.extend(errors);
                        // No test file is only a failure when the other one has none either.
                        let outcomes: &[_] = match (found_none, other_found_none) {
                            (true, false) => &[other],
                            (false, true) => &[outcome],
                            _ => &[outcome, other],
                        };
                        let worst = [Outcome::Interrupted, Outcome::Failed]
                            .into_iter()
                            .find(|it| outcomes.contains(it));
                        found_none &= other_found_none;
                        let worst = worst.unwrap_or(Outcome::Passed);
                        (worst, time.max(duration_ms), others)
                    }
                };
                if self.owed != [0, 0] {
                    self.ended = Some((from, found_none, all));
                    return None;
                }
                self.open = false;
                Some(Event::RunFinished {
                    outcome: all.0,
                    duration_ms: all.1,
                    errors: all.2,
                })
            }
            event => Some(event),
        }
    }

    /// The part of an order for the native engine and for this one.
    fn divide(&mut self, command: &Command) -> [Option<Command>; 2] {
        let Command::Run {
            files,
            filters,
            changed,
            name_pattern,
            update,
        } = command
        else {
            return [Some(command.clone()), Some(command.clone())];
        };
        self.open = false;
        [false, true].map(|side| {
            let is_mine = |file: &&FileId| {
                let project = file.project.as_ref();
                let is_there = project.is_some_and(|it| self.projects.contains(it));
                (is_there || self.files.contains(file)) == side
            };
            let mine: Vec<_> = files.iter().filter(is_mine).cloned().collect();
            // An empty list would mean every file.
            if mine.is_empty() && !files.is_empty() {
                return None;
            }
            self.owed[usize::from(side)] += 1;
            Some(Command::Run {
                files: mine,
                filters: filters.clone(),
                changed: changed.clone(),
                name_pattern: name_pattern.clone(),
                update: *update,
            })
        })
    }
}

enum Inner {
    Process(Box<Process>),
    Native {
        handle: Box<milon_native::Handle>,
        /// What to start instead.
        root: PathBuf,
        settings: Box<Settings>,
        /// Orders so far, for the engine that takes over.
        sent: Vec<Command>,
        ready: bool,
        done: bool,
        /// The teardown of `globalSetup` failed.
        failed: bool,
    },
}

impl Engine {
    pub fn start(kind: Kind, root: &Path, settings: Settings) -> io::Result<Self> {
        let inner = match kind {
            Kind::Vitest => Inner::Process(Box::new(Process::vitest(root, &settings)?)),
            Kind::Native => Inner::Native {
                handle: Box::new(milon_native::start(root, settings.clone())),
                root: root.to_owned(),
                settings: Box::new(settings),
                sent: Vec::new(),
                ready: false,
                done: false,
                failed: false,
            },
        };
        Ok(Self {
            inner,
            side: None,
            pending: None,
            leaving: false,
        })
    }

    /// `None` means the engine is gone.
    pub async fn next_event(&mut self) -> Option<Event> {
        if let Some(event) = self.pending.take() {
            return Some(event);
        }
        let (reason, was_ready) = match &mut self.inner {
            Inner::Process(process) => return process.next_event().await,
            Inner::Native {
                handle,
                root,
                settings,
                sent,
                ready,
                done,
                failed,
            } => loop {
                let side_waits = self.side.as_ref().is_some_and(|side| !side.gone);
                if *done && !side_waits {
                    return None;
                }
                let output = tokio::select! {
                    output = handle.outputs.recv(), if !*done => output,
                    event = async { self.side.as_mut().unwrap().process.next_event().await }, if side_waits => {
                        let side = self.side.as_mut().unwrap();
                        let Some(event) = event else {
                            side.gone = true;
                            // Its runs will never end.
                            if side.owed[1] > 0 && !self.leaving {
                                return Some(Event::Fatal {
                                    message: "Vitest stopped before its projects finished".into(),
                                });
                            }
                            continue;
                        };
                        match side.merge(1, event) {
                            Some(event) => return Some(event),
                            None => continue,
                        }
                    }
                };
                match output {
                    Some(milon_native::Output::Event(event)) => {
                        *ready |= matches!(event, Event::Ready { .. });
                        let event = match &mut self.side {
                            Some(side) => side.merge(0, event),
                            None => Some(event),
                        };
                        match event {
                            Some(event) => return Some(event),
                            None => continue,
                        }
                    }
                    Some(milon_native::Output::Left(_) | milon_native::Output::Unsupported(_))
                        if self.leaving => {}
                    Some(milon_native::Output::Left(left)) => {
                        let mut settings = settings.clone();
                        let (projects, message) = match left {
                            Left::Projects { projects, reason } => {
                                let run = if projects.len() == 1 { "runs" } else { "run" };
                                let names = projects.join(", ");
                                let message = format!(
                                    "{names} {run} with Vitest's own engine, because of {reason}."
                                );
                                settings
                                    .options
                                    .insert("project".into(), projects.clone().into());
                                (projects, message)
                            }
                            Left::Types => {
                                settings.only_types = true;
                                let message = "The type tests run with Vitest's own engine.";
                                (vec![], message.into())
                            }
                        };
                        let process = match Process::vitest(root, &settings) {
                            Ok(process) => process,
                            Err(error) => {
                                return Some(Event::Fatal {
                                    message: format!("could not start Node.js: {error}"),
                                });
                            }
                        };
                        let side = self.side.insert(Side {
                            process: Box::new(process),
                            projects,
                            files: BTreeSet::new(),
                            gone: false,
                            owed: [0, 0],
                            running: [false; 2],
                            has_files: [false; 2],
                            open: false,
                            ended: None,
                        });
                        // The native engine has these already.
                        for command in sent.iter() {
                            if let [_, Some(command)] = side.divide(command)
                                && let Err(error) = side.process.send(&command).await
                            {
                                return Some(Event::Fatal {
                                    message: format!("lost contact with Vitest: {error}"),
                                });
                            }
                        }
                        return Some(Event::Warning { message });
                    }
                    Some(milon_native::Output::Unsupported(reason)) => break (reason, *ready),
                    Some(milon_native::Output::ShutdownFailed) => *failed = true,
                    None => {
                        *done = true;
                    }
                }
            },
        };
        match self.fall_back(was_ready).await {
            Ok(()) => Some(Event::Warning {
                message: format!(
                    "This project runs with Vitest's own engine, because of {reason}."
                ),
            }),
            Err(error) => Some(Event::Fatal {
                message: format!("could not start Node.js: {error}"),
            }),
        }
    }

    /// Starts Vitest and repeats the orders that the native engine could not do.
    async fn fall_back(&mut self, was_ready: bool) -> io::Result<()> {
        let Inner::Native {
            root,
            settings,
            sent,
            ..
        } = &mut self.inner
        else {
            return Ok(());
        };
        let mut process = Process::vitest(root, settings)?;
        // milon already saw one `Ready` and will not give its orders again.
        process.hide_ready = was_ready;
        let last_run = sent
            .iter()
            .rposition(|command| matches!(command, Command::Run { .. }));
        if let Some(at) = last_run {
            if sent[at..].contains(&Command::Cancel) {
                self.pending = Some(Event::RunFinished {
                    outcome: Outcome::Interrupted,
                    duration_ms: 0.0,
                    errors: vec![],
                });
            } else {
                process.send(&sent[at]).await?;
            }
        }
        self.inner = Inner::Process(Box::new(process));
        self.side = None;
        Ok(())
    }

    /// Meaningful after [`Self::next_event`] returned `None`.
    pub fn exited_cleanly(&self) -> bool {
        match &self.inner {
            Inner::Process(process) => process.clean_exit == Some(true),
            Inner::Native { failed, .. } => {
                let side = self.side.as_ref();
                !failed && side.is_none_or(|side| side.process.clean_exit == Some(true))
            }
        }
    }

    pub async fn send(&mut self, command: &Command) -> io::Result<()> {
        match &mut self.inner {
            Inner::Process(process) => process.send(command).await,
            Inner::Native { handle, sent, .. } => {
                sent.push(command.clone());
                let mut command = Some(command.clone());
                if let Some(side) = &mut self.side {
                    let [mine, other] = side.divide(command.as_ref().unwrap());
                    if let Some(other) = other {
                        side.process.send(&other).await?;
                    }
                    command = mine;
                }
                let Some(command) = command else {
                    return Ok(());
                };
                handle.commands.send(command).map_err(io::Error::other)
            }
        }
    }

    /// Asks the engine to exit. Keep reading events until `None`: a teardown can still
    /// print, and takes as long as it needs. Dropping the engine kills it.
    pub async fn request_shutdown(&mut self) {
        self.leaving = true;
        match &mut self.inner {
            Inner::Process(process) => process.request_shutdown().await,
            // The engine may already be gone, and gone is what we want.
            Inner::Native { handle, .. } => {
                drop(handle.commands.send(Command::Shutdown));
                if let Some(side) = &mut self.side {
                    side.process.request_shutdown().await;
                }
            }
        }
    }
}

/// An engine in a process of its own, such as Vitest.
struct Process {
    child: Child,
    stdin: ChildStdin,
    events: mpsc::Receiver<Event>,
    /// Whether the engine exited with code 0. `None` while it runs.
    clean_exit: Option<bool>,
    /// When to stop waiting for a dead engine. Absolute, because callers drop and restart
    /// `next_event` many times per second.
    drain_until: Option<Instant>,
    /// milon already knows an engine is ready, see [`Engine::fall_back`].
    hide_ready: bool,
    #[cfg(unix)]
    group: Option<nix::unistd::Pid>,
}

impl Process {
    /// Starts the Vitest installed in `root`.
    fn vitest(root: &Path, settings: &Settings) -> io::Result<Self> {
        let mut command = tokio::process::Command::new("node");
        command
            .args(["--input-type=module", "--eval", VITEST_ADAPTER])
            .arg(serde_json::to_string(settings)?)
            .current_dir(root);
        Self::spawn(command)
    }

    fn spawn(mut command: tokio::process::Command) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Its own group, so Ctrl-C reaches only milon, which then cancels cleanly, and
        // so a stuck engine can be killed together with its workers.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x0000_0200); // CREATE_NEW_PROCESS_GROUP

        let mut child = command.spawn()?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");

        let (sender, events) = mpsc::channel(EVENT_BUFFER);
        tokio::spawn(forward(stdout, Stream::Stdout, sender.clone()));
        tokio::spawn(forward(stderr, Stream::Stderr, sender));

        Ok(Self {
            #[cfg(unix)]
            group: child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .map(nix::unistd::Pid::from_raw),
            child,
            stdin,
            events,
            clean_exit: None,
            drain_until: None,
            hide_ready: false,
        })
    }

    async fn next_event(&mut self) -> Option<Event> {
        let mut event = self.read_event().await;
        if self.hide_ready && matches!(event, Some(Event::Ready { .. })) {
            self.hide_ready = false;
            event = self.read_event().await;
        }
        event
    }

    /// `None` means the engine is gone.
    async fn read_event(&mut self) -> Option<Event> {
        if self.clean_exit.is_none() {
            let status = tokio::select! {
                biased;
                event = self.events.recv() => match event {
                    Some(event) => return Some(event),
                    // Both pipes closed, so the exit follows.
                    None => {
                        let until = *self
                            .drain_until
                            .get_or_insert_with(|| Instant::now() + DRAIN_GRACE);
                        timeout_at(until, self.child.wait()).await.ok()
                    }
                },
                status = self.child.wait() => Some(status),
            };
            self.clean_exit = Some(matches!(status, Some(Ok(status)) if status.success()));
            self.drain_until = Some(Instant::now() + DRAIN_GRACE);
            self.kill();
        }
        let until = self.drain_until?;
        timeout_at(until, self.events.recv()).await.ok().flatten()
    }

    async fn send(&mut self, command: &Command) -> io::Result<()> {
        let mut line = serde_json::to_vec(command)?;
        line.push(b'\n');
        self.stdin.write_all(&line).await?;
        self.stdin.flush().await
    }

    async fn request_shutdown(&mut self) {
        // The engine may already be gone, and gone is what we want.
        let _ = self.send(&Command::Shutdown).await;
    }

    /// Kills the engine and its workers.
    fn kill(&mut self) {
        let _ = self.child.start_kill();
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Waits until the system asks milon to end, for example because the editor closed the
/// terminal. Dying right away would leave the engine and its workers behind.
pub async fn terminated() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let (Ok(mut terminate), Ok(mut hangup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = hangup.recv() => {}
            }
            return;
        }
    }
    std::future::pending().await
}

async fn forward(source: impl AsyncRead + Unpin, stream: Stream, sender: mpsc::Sender<Event>) {
    let mut reader = BufReader::new(source);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        // Test output can be any bytes, so invalid UTF-8 must not end the stream.
        let text = String::from_utf8_lossy(&buffer);
        let Some(event) = parse(text.trim_end_matches(['\r', '\n']), stream) else {
            continue;
        };
        if sender.send(event).await.is_err() {
            return;
        }
    }
}

fn parse(line: &str, stream: Stream) -> Option<Event> {
    if line.is_empty() {
        return None;
    }
    let decoded = match stream {
        Stream::Stdout => decode_event(line),
        Stream::Stderr => None,
    };
    Some(match decoded {
        Some(Ok(Event::Ready { protocol, .. })) if protocol != PROTOCOL_VERSION => Event::Fatal {
            message: format!(
                "the engine speaks protocol {protocol}, milon speaks {PROTOCOL_VERSION}"
            ),
        },
        Some(Ok(event)) => event,
        Some(Err(error)) => Event::Fatal {
            message: format!("unreadable message from the engine: {error}"),
        },
        None => Event::Log {
            stream,
            text: line.to_owned(),
            file: None,
        },
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str) -> Process {
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", script]);
        Process::spawn(command).unwrap()
    }

    #[tokio::test]
    async fn stray_output_becomes_a_log() {
        let mut engine = shell("printf 'hello\\n'");
        assert_eq!(
            engine.next_event().await,
            Some(Event::Log {
                stream: Stream::Stdout,
                text: "hello".into(),
                file: None
            })
        );
        assert_eq!(engine.next_event().await, None);
    }

    #[tokio::test]
    async fn another_protocol_version_is_fatal() {
        let mut engine = shell(
            r#"printf '\036{"type":"ready","protocol":99,"engine":"x","engine_version":"1"}\n'"#,
        );
        assert!(matches!(
            engine.next_event().await,
            Some(Event::Fatal { .. })
        ));
    }

    #[tokio::test]
    async fn dropping_the_engine_kills_its_workers() {
        let mut engine = shell("sleep 60 & echo $!; wait");
        let Some(Event::Log { text: worker, .. }) = engine.next_event().await else {
            panic!("expected the worker id");
        };
        let worker = nix::unistd::Pid::from_raw(worker.parse().unwrap());
        drop(engine);

        for _ in 0..100 {
            // A killed orphan stays visible until init reaps it.
            if nix::sys::signal::kill(worker, None).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("worker survived");
    }

    const PASSES: &str = "import { it } from 'vitest'\nit('x', () => {})\n";
    const FAILS: &str = "import { it } from 'vitest'\nit('x', () => { throw new Error('no') })\n";

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The files and the outcome of the next run.
    async fn next_run(engine: &mut Engine) -> (Vec<String>, Outcome) {
        let mut files = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(30), engine.next_event());
            match event.await.expect("a run ends").expect("the engine lives") {
                Event::FileFinished { file, .. } => files.push(file.path),
                Event::RunFinished { outcome, .. } => {
                    files.sort();
                    return (files, outcome);
                }
                Event::Fatal { message } => panic!("{message}"),
                _ => {}
            }
        }
    }

    /// The first project runs in the native engine and the second one in Vitest.
    #[tokio::test]
    async fn two_engines_watch_like_one() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/tmp-two-engines");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let folder = Folder(root);
        let write = |file: &str, text: &str| std::fs::write(folder.0.join(file), text).unwrap();
        write(
            "vitest.config.mjs",
            "const project = (name, isolate) => ({ test: { name, isolate, include: [`${name}.test.ts`] } })
export default { test: { projects: [project('a', true), project('b', false)] } }",
        );
        write("a.test.ts", PASSES);
        write("b.test.ts", PASSES);
        let settings = Settings {
            watch: true,
            ..Settings::default()
        };
        let mut engine = Engine::start(Kind::Native, &folder.0, settings).unwrap();
        let run = Command::Run {
            files: vec![],
            filters: vec![],
            changed: None,
            name_pattern: None,
            update: false,
        };
        engine.send(&run).await.unwrap();
        let both = vec!["a.test.ts".to_owned(), "b.test.ts".to_owned()];
        assert_eq!(next_run(&mut engine).await, (both, Outcome::Passed));
        // Vitest starts to watch a moment after its run.
        tokio::time::sleep(Duration::from_millis(500)).await;
        for file in ["a.test.ts", "b.test.ts"] {
            for (text, outcome) in [(FAILS, Outcome::Failed), (PASSES, Outcome::Passed)] {
                write(file, text);
                let expected = (vec![file.to_owned()], outcome);
                assert_eq!(next_run(&mut engine).await, expected);
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        engine.request_shutdown().await;
        while engine.next_event().await.is_some() {}
        assert!(engine.exited_cleanly());
    }

    /// Only the type tests run in Vitest, and its compiler notices changes by itself.
    #[tokio::test]
    async fn type_tests_watch_next_to_the_others() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../fixtures/tmp-watch-types-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let folder = Folder(root);
        let write = |file: &str, text: &str| std::fs::write(folder.0.join(file), text).unwrap();
        let types = |kind: &str| {
            format!(
                "import {{ expectTypeOf, it }} from 'vitest'\nimport {{ one }} from './one'\nit('x', () => expectTypeOf(one()).toEqualTypeOf<{kind}>())\n"
            )
        };
        write(
            "vitest.config.mjs",
            "export default { test: { typecheck: { enabled: true } } }",
        );
        write(
            "tsconfig.json",
            r#"{ "compilerOptions": { "strict": true, "module": "esnext", "moduleResolution": "bundler", "skipLibCheck": true, "types": [] } }"#,
        );
        write("one.ts", "export const one = () => 1\n");
        write(
            "a.test.ts",
            "import { expect, it } from 'vitest'\nimport { one } from './one'\nit('x', () => expect(one()).toBe(1))\n",
        );
        write("b.test-d.ts", &types("number"));
        write(
            "c.test-d.ts",
            "import { it } from 'vitest'\nit('x', () => {})\n",
        );
        let settings = Settings {
            watch: true,
            ..Settings::default()
        };
        let mut engine = Engine::start(Kind::Native, &folder.0, settings).unwrap();
        let run = Command::Run {
            files: vec![],
            filters: vec![],
            changed: None,
            name_pattern: None,
            update: false,
        };
        engine.send(&run).await.unwrap();
        let [test, type_test] = ["a.test.ts", "b.test-d.ts"].map(str::to_owned);
        // New files can make the compiler start twice.
        until(&mut engine, &type_test, Outcome::Passed).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        for (kind, outcome) in [("string", Outcome::Failed), ("number", Outcome::Passed)] {
            write("b.test-d.ts", &types(kind));
            until(&mut engine, &type_test, outcome).await;
        }
        // Both engines notice this one. A late notice of the last change can bring one more run.
        write("one.ts", "export const one = () => 'one'\n");
        let mut left = BTreeSet::from([test.clone(), type_test.clone()]);
        while !left.is_empty() {
            let (files, outcome) = next_run(&mut engine).await;
            if outcome == Outcome::Failed {
                left.retain(|file| !files.contains(file));
            }
        }
        // The interface asks for a single file by its name.
        for path in [test, type_test.clone()] {
            let again = Command::Run {
                files: vec![FileId {
                    path: path.clone(),
                    project: None,
                }],
                filters: vec![],
                changed: None,
                name_pattern: None,
                update: false,
            };
            engine.send(&again).await.unwrap();
            // The compiler can still be in a run of its own, which this one ends.
            until(&mut engine, &path, Outcome::Failed).await;
        }
        // A file that is gone must not come back with the next change. What came before is fine.
        quiet(&mut engine, &mut crate::state::RunState::default()).await;
        std::fs::remove_file(folder.0.join("c.test-d.ts")).unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        write("b.test-d.ts", &types("string"));
        let mut seen = vec![];
        let mut passed = false;
        loop {
            let event = tokio::time::timeout(Duration::from_secs(30), engine.next_event());
            match event.await.expect("a run ends").expect("the engine lives") {
                Event::RunStarted { files, .. } => {
                    seen = files.into_iter().map(|file| file.path).collect();
                    passed = false;
                }
                Event::FileFinished { file, status, .. } => {
                    passed |= file.path == type_test && status == milon_protocol::Status::Passed;
                    seen.push(file.path);
                }
                Event::RunFinished { .. } if passed => break,
                _ => {}
            }
        }
        assert!(!seen.contains(&"c.test-d.ts".to_owned()), "{seen:?}");
        engine.request_shutdown().await;
        while engine.next_event().await.is_some() {}
    }

    /// On macOS the compiler can say that it starts and that it is done at once.
    #[cfg(unix)]
    #[tokio::test]
    async fn type_tests_run_again_after_a_fast_compiler() {
        use std::os::unix::fs::PermissionsExt;

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../fixtures/tmp-fast-types-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let folder = Folder(root);
        let write = |file: &str, text: &str| std::fs::write(folder.0.join(file), text).unwrap();
        let checker = folder.0.join("checker.mjs");
        write(
            "checker.mjs",
            "#!/usr/bin/env node
import { existsSync, rmSync } from 'node:fs'
console.log('Found 0 errors. Watching for file changes.')
setInterval(() => {
  if (!existsSync('changed')) return
  rmSync('changed')
  process.stdout.write('File change detected.\\nFound 0 errors. Watching for file changes.\\n')
}, 10)
",
        );
        std::fs::set_permissions(&checker, std::fs::Permissions::from_mode(0o755)).unwrap();
        write(
            "vitest.config.mjs",
            "export default { test: { typecheck: { enabled: true, checker: `${import.meta.dirname}/checker.mjs` } } }",
        );
        write("a.test-d.ts", PASSES);
        let settings = Settings {
            watch: true,
            ..Settings::default()
        };
        let mut engine = Engine::start(Kind::Native, &folder.0, settings).unwrap();
        let mut state = crate::state::RunState::default();
        let file = FileId {
            path: "a.test-d.ts".into(),
            project: None,
        };
        for files in [vec![], vec![file.clone()], vec![file.clone()]] {
            let run = Command::Run {
                files,
                filters: vec![],
                changed: None,
                name_pattern: None,
                update: false,
            };
            engine.send(&run).await.unwrap();
            // Every order shows the file, also when the compiler had nothing to do.
            let mut shown = false;
            loop {
                let event = tokio::time::timeout(Duration::from_secs(30), engine.next_event());
                let event = event.await.expect("a run ends").expect("the engine lives");
                state.apply(&event);
                shown |= matches!(event, Event::FileFinished { .. });
                if matches!(event, Event::RunFinished { .. }) {
                    break;
                }
            }
            assert!(shown);
            write("changed", "");
            quiet(&mut engine, &mut state).await;
            assert_eq!(state.test_counts().passed, 1);
            assert_eq!(state.test_counts().skipped, 0);
            assert_eq!(state.run_done, 1);
        }
    }

    /// Waits until nothing comes any more.
    async fn quiet(engine: &mut Engine, state: &mut crate::state::RunState) {
        let wait = Duration::from_millis(700);
        while let Ok(event) = tokio::time::timeout(wait, engine.next_event()).await {
            state.apply(&event.expect("the engine lives"));
        }
    }

    /// Waits for the run in which `file` ends like this. The watcher and the compiler can both
    /// start one for the same change.
    async fn until(engine: &mut Engine, file: &String, outcome: Outcome) {
        while {
            let (files, found) = next_run(engine).await;
            !(files.contains(file) && found == outcome)
        } {}
    }
}

#[cfg(test)]
mod merging {
    use super::*;

    /// What one engine says about one run.
    #[derive(Clone, Copy, Debug)]
    struct Said {
        files: bool,
        outcome: Outcome,
        error: bool,
    }

    fn all_said() -> Vec<Said> {
        let mut all = vec![];
        for outcome in [Outcome::Passed, Outcome::Failed, Outcome::Interrupted] {
            for (files, error) in [(true, false), (true, true), (false, false), (false, true)] {
                // An error outside the tests never leaves a run that passed.
                if !(error && outcome == Outcome::Passed) {
                    all.push(Said {
                        files,
                        outcome,
                        error,
                    });
                }
            }
        }
        all
    }

    fn events(from: usize, said: Said) -> [Event; 2] {
        let file = FileId {
            path: format!("{from}.test.ts"),
            project: None,
        };
        let error = UnhandledError {
            path: Some(format!("{from}")),
            error: milon_protocol::TestError {
                name: "Error".into(),
                message: String::new(),
                diff: None,
                stack: vec![],
            },
        };
        [
            Event::RunStarted {
                files: said.files.then_some(file).into_iter().collect(),
                complete: true,
                joins: false,
            },
            Event::RunFinished {
                outcome: said.outcome,
                duration_ms: 1.0 + from as f64,
                errors: said.error.then_some(error).into_iter().collect(),
            },
        ]
    }

    /// Every order in which the events of two engines can arrive.
    fn orders(left: usize, right: usize) -> Vec<Vec<usize>> {
        if left + right == 0 {
            return vec![vec![]];
        }
        let mut all = vec![];
        for (from, rest) in [
            (0, left.checked_sub(1).map(|it| (it, right))),
            (1, right.checked_sub(1).map(|it| (left, it))),
        ] {
            for mut order in rest.into_iter().flat_map(|(a, b)| orders(a, b)) {
                order.insert(0, from);
                all.push(order);
            }
        }
        all
    }

    fn side() -> Side {
        Side {
            // Nothing here talks to it.
            process: Box::new(Process::spawn(tokio::process::Command::new("node")).unwrap()),
            projects: vec![],
            files: BTreeSet::new(),
            gone: false,
            owed: [0, 0],
            running: [false; 2],
            has_files: [false; 2],
            open: false,
            ended: None,
        }
    }

    const RUN: Command = Command::Run {
        files: vec![],
        filters: vec![],
        changed: None,
        name_pattern: None,
        update: false,
    };

    /// Not a sample: every pair of results, in every order. So for one run this is a proof.
    #[tokio::test]
    async fn two_engines_always_look_like_one_run() {
        let mut side = side();
        for a in all_said() {
            for b in all_said() {
                for order in orders(2, 2) {
                    side.divide(&RUN);
                    let mut left = [events(0, a), events(1, b)].map(Vec::from);
                    let shown: Vec<_> = order
                        .iter()
                        .filter_map(|&from| side.merge(from, left[from].remove(0)))
                        .collect();
                    let what = format!("{a:?} {b:?} {order:?} {shown:?}");

                    let joins: Vec<_> = shown
                        .iter()
                        .filter_map(|event| match event {
                            Event::RunStarted { joins, .. } => Some(*joins),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(joins, [false, true], "{what}");
                    let ends = shown
                        .iter()
                        .filter(|it| matches!(it, Event::RunFinished { .. }));
                    assert_eq!(ends.count(), 1, "{what}");
                    let Some(Event::RunFinished {
                        outcome,
                        duration_ms,
                        errors,
                    }) = shown.last()
                    else {
                        panic!("{what}");
                    };
                    // Without a file, an engine only fails when the other says the same.
                    let empty = |it: Said| !it.files && it.outcome == Outcome::Failed && !it.error;
                    let both = match (empty(a), empty(b)) {
                        (true, false) => vec![b.outcome],
                        (false, true) => vec![a.outcome],
                        _ => vec![a.outcome, b.outcome],
                    };
                    let expected = [Outcome::Interrupted, Outcome::Failed]
                        .into_iter()
                        .find(|it| both.contains(it))
                        .unwrap_or(Outcome::Passed);
                    assert_eq!(*outcome, expected, "{what}");
                    assert!((*duration_ms - 2.0).abs() < 0.1, "{what}");
                    let count = usize::from(a.error) + usize::from(b.error);
                    assert_eq!(errors.len(), count, "{what}");
                    assert!(side.owed == [0, 0] && !side.open && side.ended.is_none());
                }
            }
        }
    }

    /// While watching, the compiler of the type tests starts runs by itself, and an order can come
    /// at any moment. Whatever comes first, the last word is that the run ended.
    #[tokio::test]
    async fn a_run_always_ends_while_watching() {
        // `o` is an order for a type test, `S` a start and `F` an end that Vitest says.
        let vitest = [
            "oSF", "SFoSF", "SoFSF", "SoSF", "oSSF", "SSoSF", "SoSSF", "ooSFSF", "ooSSF",
        ];
        let passed = Said {
            files: true,
            outcome: Outcome::Passed,
            error: false,
        };
        let type_test = FileId {
            path: "1.test.ts".into(),
            project: None,
        };
        let order = Command::Run {
            files: vec![type_test.clone()],
            filters: vec![],
            changed: None,
            name_pattern: None,
            update: false,
        };
        let mut side = side();
        side.files.insert(type_test);
        for vitest in vitest {
            // The native engine can notice changes in between.
            for native in ["", "SF", "SFSF"] {
                for turns in orders(native.len(), vitest.len()) {
                    let mut left = [native.chars(), vitest.chars()];
                    let mut last = None;
                    for &from in &turns {
                        let [start, end] = events(from, passed);
                        match left[from].next().unwrap() {
                            'o' => drop(side.divide(&order)),
                            'S' => last = side.merge(from, start),
                            _ => last = side.merge(from, end),
                        }
                    }
                    let what = format!("{vitest} {native} {turns:?}");
                    assert!(matches!(last, Some(Event::RunFinished { .. })), "{what}");
                    assert_eq!(side.owed, [0, 0], "{what}");
                }
            }
        }
    }
}
