//! Asks the project's own Vite for the files that Rust cannot compile, see `vite.mjs`.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{glob::slashes, worker};

/// One file as Vite compiled it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Compiled {
    pub id: String,
    pub code: String,
    pub map: String,
    /// Files by the text or address that the code asks for.
    pub resolved: BTreeMap<String, String>,
    pub error: Option<String>,
    pub error_name: Option<String>,
    pub error_at: Option<(u32, u32)>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Broken { broken: String },
    Modules { modules: Vec<Compiled> },
    Resolved { resolved: Option<String> },
}

/// Starts Node.js at the first question. The answers block, because no test can start without.
pub struct Vite {
    root: PathBuf,
    cache: PathBuf,
    vitest: PathBuf,
    options: serde_json::Map<String, serde_json::Value>,
    process: Option<Process>,
    /// milon is gone.
    closed: Arc<AtomicBool>,
}

struct Process {
    child: Child,
    /// Lines, from a thread of their own.
    answers: Receiver<Vec<u8>>,
}

impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Ok(id) = i32::try_from(self.child.id()) {
            use nix::{
                sys::signal::{Signal, killpg},
                unistd::Pid,
            };
            // Plugins can start processes of their own.
            let _ = killpg(Pid::from_raw(id), Signal::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Vite {
    pub fn new(
        root: &Path,
        cache: &Path,
        vitest: &Path,
        options: &serde_json::Map<String, serde_json::Value>,
        closed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            root: root.to_owned(),
            cache: cache.to_owned(),
            vitest: vitest.to_owned(),
            options: options.clone(),
            process: None,
            closed,
        }
    }

    /// `Err` says why only Vitest itself can run the project.
    pub fn compile(
        &mut self,
        project: &str,
        environment: &str,
        ids: &[&str],
    ) -> Result<Vec<Compiled>, String> {
        let question = json!({ "project": project, "environment": environment, "ids": ids });
        match self.ask(&question)? {
            Answer::Modules { modules } => Ok(modules),
            _ => Err("a plugin that stopped Vite".into()),
        }
    }

    pub fn resolve(
        &mut self,
        project: &str,
        environment: &str,
        importer: &str,
        id: &str,
    ) -> Option<String> {
        let question =
            json!({ "project": project, "environment": environment, "resolve": [id, importer] });
        match self.ask(&question) {
            Ok(Answer::Resolved { resolved }) => resolved,
            _ => None,
        }
    }

    /// Files changed. Plugins remember other files in ways that only a new process forgets, such
    /// as the types that a Vue component imports. The next question starts one.
    pub fn forget(&mut self) {
        self.process = None;
    }

    /// The config changed.
    pub fn restart(&mut self, vitest: &Path) {
        self.vitest = vitest.to_owned();
        self.process = None;
    }

    fn ask(&mut self, question: &serde_json::Value) -> Result<Answer, String> {
        let process = match &mut self.process {
            Some(process) => process,
            none => none.insert(
                start(&self.root, &self.cache, &self.vitest, &self.options)
                    .map_err(|error| format!("Node.js did not start ({error})"))?,
            ),
        };
        let answer = say(process, question).and_then(|()| listen(process, &self.closed));
        match answer {
            Ok(Answer::Broken { broken }) => Err(format!("a plugin that failed ({broken})")),
            Ok(answer) => Ok(answer),
            Err(error) => {
                self.process = None;
                Err(format!("a plugin that stopped Vite ({error})"))
            }
        }
    }
}

fn say(process: &mut Process, question: &serde_json::Value) -> std::io::Result<()> {
    let stdin = process.child.stdin.as_mut().expect("stdin is piped");
    stdin.write_all(format!("{question}\n").as_bytes())
}

fn listen(process: &Process, closed: &AtomicBool) -> std::io::Result<Answer> {
    loop {
        let line = match process.answers.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => line,
            // A plugin that never ends must not keep the workers alive after milon.
            Err(RecvTimeoutError::Timeout) if !closed.load(Ordering::Relaxed) => continue,
            Err(_) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
        };
        // Plugins print too.
        if let Some(answer) = line.strip_prefix(b"\x1e") {
            return Ok(serde_json::from_slice(answer)?);
        }
    }
}

fn start(
    root: &Path,
    cache: &Path,
    vitest: &Path,
    options: &serde_json::Map<String, serde_json::Value>,
) -> std::io::Result<Process> {
    let mut command = Command::new("node");
    command
        .arg(worker::script(cache, worker::VITE)?)
        .arg(json!({ "vitest": slashes(vitest), "options": options }).to_string())
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
    let (sender, answers) = channel();
    std::thread::spawn(move || {
        let mut line = Vec::new();
        while let Ok(1..) = stdout.read_until(b'\n', &mut line) {
            if sender.send(std::mem::take(&mut line)).is_err() {
                return;
            }
        }
    });
    Ok(Process { child, answers })
}
