//! Runs an engine process and speaks the protocol with it.

use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use milon_protocol::{Command, Event, Outcome, PROTOCOL_VERSION, Stream, decode_event};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin},
    sync::mpsc,
    time::{Instant, sleep_until, timeout_at},
};

/// Embedded so milon stays a single binary with nothing to install in the project.
const VITEST_ADAPTER: &str = include_str!("vitest_adapter.mjs");

/// Results must never be dropped. When the reader falls behind, this bound makes the
/// engine wait instead of letting memory grow.
const EVENT_BUFFER: usize = 1024;

/// Longer than the 10 s that Vitest gives a teardown by default.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(15);

/// How long to wait for output that is still in the pipes of a dead engine. A process
/// that left the group can hold them open forever.
const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// Which code runs the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// milon's own engine. Falls back to Vitest when the project needs something it lacks.
    Native,
    Vitest,
    /// Only Vitest can measure it.
    Coverage,
}

pub struct Engine {
    inner: Inner,
    /// Comes before what the engine says.
    pending: Option<Event>,
}

enum Inner {
    Process(Box<Process>),
    Native {
        handle: milon_native::Handle,
        /// What to start instead.
        root: PathBuf,
        watch: bool,
        /// Orders so far, for the engine that takes over.
        sent: Vec<Command>,
        ready: bool,
        done: bool,
        /// The teardown of `globalSetup` failed.
        failed: bool,
    },
}

impl Engine {
    pub fn start(kind: Kind, root: &Path, watch: bool) -> io::Result<Self> {
        let inner = match kind {
            Kind::Vitest => Inner::Process(Box::new(Process::vitest(root, watch, false)?)),
            Kind::Coverage => Inner::Process(Box::new(Process::vitest(root, watch, true)?)),
            Kind::Native => Inner::Native {
                handle: milon_native::start(root, watch),
                root: root.to_owned(),
                watch,
                sent: Vec::new(),
                ready: false,
                done: false,
                failed: false,
            },
        };
        Ok(Self {
            inner,
            pending: None,
        })
    }

    /// `None` means the engine is gone.
    pub async fn next_event(&mut self) -> Option<Event> {
        if let Some(event) = self.pending.take() {
            return Some(event);
        }
        let (reason, was_ready) = match &mut self.inner {
            Inner::Process(process) => return process.next_event().await,
            Inner::Native { done: true, .. } => return None,
            Inner::Native {
                handle,
                ready,
                done,
                failed,
                ..
            } => loop {
                match handle.outputs.recv().await {
                    Some(milon_native::Output::Event(event)) => {
                        *ready |= matches!(event, Event::Ready { .. });
                        return Some(event);
                    }
                    Some(milon_native::Output::Unsupported(reason)) => break (reason, *ready),
                    Some(milon_native::Output::ShutdownFailed) => *failed = true,
                    None => {
                        *done = true;
                        return None;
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
            root, watch, sent, ..
        } = &mut self.inner
        else {
            return Ok(());
        };
        let mut process = Process::vitest(root, *watch, false)?;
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
        Ok(())
    }

    /// Meaningful after [`Self::next_event`] returned `None`.
    pub fn exited_cleanly(&self) -> bool {
        match &self.inner {
            Inner::Process(process) => process.clean_exit == Some(true),
            Inner::Native { failed, .. } => !failed,
        }
    }

    pub async fn send(&mut self, command: &Command) -> io::Result<()> {
        match &mut self.inner {
            Inner::Process(process) => process.send(command).await,
            Inner::Native { handle, sent, .. } => {
                sent.push(command.clone());
                handle
                    .commands
                    .send(command.clone())
                    .map_err(io::Error::other)
            }
        }
    }

    /// Asks the engine to exit. Keep reading events until `None`: a teardown can still
    /// print, and an engine that does not stop in time is killed there.
    pub async fn request_shutdown(&mut self) {
        match &mut self.inner {
            Inner::Process(process) => process.request_shutdown().await,
            // The engine may already be gone, and gone is what we want.
            Inner::Native { handle, .. } => drop(handle.commands.send(Command::Shutdown)),
        }
    }
}

/// An engine in a process of its own, such as Vitest.
struct Process {
    child: Child,
    stdin: ChildStdin,
    events: mpsc::Receiver<Event>,
    /// Set once shutdown was requested.
    deadline: Option<Instant>,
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
    /// Starts the Vitest installed in `root`. With `watch`, it also runs the affected
    /// tests when a file changes.
    fn vitest(root: &Path, watch: bool, coverage: bool) -> io::Result<Self> {
        let mut command = tokio::process::Command::new("node");
        command
            .args(["--input-type=module", "--eval", VITEST_ADAPTER])
            .arg(if watch { "watch" } else { "once" })
            .args(coverage.then_some("coverage"))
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
            deadline: None,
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
            let deadline = self.deadline;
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
                () = async { sleep_until(deadline.unwrap()).await }, if deadline.is_some() => None,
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
        self.deadline = Some(Instant::now() + SHUTDOWN_GRACE);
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
}
