//! The Node process that runs `globalSetup` and its teardown, see `setup.mjs`.

use std::{collections::BTreeMap, io, path::Path, process::Stdio, time::Duration};

use milon_protocol::Stream;
use tokio::{
    process::{ChildStdin, Command},
    sync::{mpsc, oneshot},
    time::timeout,
};

use crate::worker::{self, Reply};

/// Workers count from 1.
pub const HOST: usize = 0;

/// Longer than the 10 s that Vitest gives a teardown by default.
pub const TEARDOWN_GRACE: Duration = Duration::from_secs(15);

/// How long to wait for output of a dead process. A process that it left behind can hold
/// the pipes open forever.
const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// What the setup left for the workers.
#[derive(Default)]
pub struct Setup {
    /// Variables that it changed. `None` means deleted.
    pub env: BTreeMap<String, Option<String>>,
    /// Per project name, what `inject` returns, as Node serialized it.
    pub provided: BTreeMap<String, String>,
}

pub struct Host {
    /// Closing it starts the teardown.
    pub stdin: Option<ChildStdin>,
    /// Dropping it kills the process.
    _alive: oneshot::Sender<()>,
    #[cfg(unix)]
    group: Option<nix::unistd::Pid>,
}

impl Host {
    /// `projects` are the ones that have files to run, or `None` for all of them.
    pub fn start(
        root: &Path,
        watch: bool,
        projects: Option<Vec<&str>>,
        replies: &mpsc::UnboundedSender<(usize, Reply)>,
    ) -> io::Result<Self> {
        let arguments = serde_json::json!({ "root": root, "watch": watch, "projects": projects });
        let mut command = Command::new("node");
        command
            .args(["--input-type=module", "--eval", include_str!("setup.mjs")])
            .arg(arguments.to_string())
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Ctrl-C must reach only milon, or nothing would run the teardown.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x0000_0200); // CREATE_NEW_PROCESS_GROUP
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let readers = [
            tokio::spawn(worker::read(HOST, stdout, Stream::Stdout, replies.clone())),
            tokio::spawn(worker::read(HOST, stderr, Stream::Stderr, replies.clone())),
        ];
        #[cfg(unix)]
        let group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .map(nix::unistd::Pid::from_raw);
        let (alive, mut dropped) = oneshot::channel::<()>();
        let replies = replies.clone();
        // The exit is what counts, not the end of the output, see `DRAIN_GRACE`.
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                _ = &mut dropped => {
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            // What it said goes first.
            for mut reader in readers {
                if timeout(DRAIN_GRACE, &mut reader).await.is_err() {
                    reader.abort();
                }
            }
            let clean = status.is_ok_and(|status| status.success());
            let _ = replies.send((HOST, Reply::HostExited { clean }));
        });
        Ok(Self {
            stdin,
            _alive: alive,
            #[cfg(unix)]
            group,
        })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        }
    }
}
