//! milon's own test engine.
//!
//! Rust finds the test files, compiles them, follows their imports, decides what runs where
//! and watches for changes. Node.js only runs the compiled code, in processes that stay
//! warm, with the test runtime of the Vitest installed in the project.

mod config;
mod expand;
mod glob;
mod graph;
mod pack;
mod probe;
mod resolve;
mod session;
mod setup;
mod transform;
mod vite;
mod watch;
mod worker;

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use milon_protocol::{Command, Event, Settings};
use tokio::sync::mpsc;

pub use config::Left;
pub use session::Output;

pub struct Handle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub outputs: mpsc::UnboundedReceiver<Output>,
    /// Tells the engine to stop waiting for Vite, which its thread cannot hear otherwise.
    closed: Arc<AtomicBool>,
    /// Closes when the engine thread ends.
    ended: std::sync::mpsc::Receiver<()>,
}

impl Drop for Handle {
    /// Waits a moment for the engine to kill its processes. Without this, a test that never
    /// ends would keep its process alive after milon.
    fn drop(&mut self) {
        let (closed, _) = mpsc::unbounded_channel();
        self.closed.store(true, Ordering::Relaxed);
        drop(std::mem::replace(&mut self.commands, closed));
        let _ = self.ended.recv_timeout(Duration::from_secs(1));
    }
}

/// The code in a file as Node.js reads it. Bytes that are not UTF-8 are not an error.
fn read_code(path: &Path) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

/// The path without links, in the form that Node and git use too.
pub fn real_path(path: &Path) -> io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    // Neither understands the `\\?\` prefix of Windows.
    Ok(
        match path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
            Some(short) => short.into(),
            None => path,
        },
    )
}

/// Makes one coverage report of what the parts of a run kept. Returns whether it reaches the
/// thresholds.
pub async fn merge_coverage(
    root: &Path,
    options: &serde_json::Map<String, serde_json::Value>,
    files: &[PathBuf],
    mut say: impl FnMut(Event),
) -> Result<bool, String> {
    let root = real_path(root).map_err(|error| error.to_string())?;
    let vitest = resolve::PackageResolver::default()
        .resolve(
            &root.join("x.js"),
            transform::Request::Import,
            "vitest/node",
        )
        .ok_or_else(|| format!("Vitest is not installed in {}", root.display()))?;
    let vitest = Path::new(&vitest).ancestors().nth(2).unwrap_or(&root);
    let (sender, mut replies) = mpsc::unbounded_channel();
    let started =
        worker::script(&probe::cache_folder(&root), worker::COVERAGE).and_then(|script| {
            let kind = (0, "helper".to_owned());
            worker::Worker::start(1, kind, &root, &[], false, &script, &sender)
        });
    let reporter = started.map_err(|error| format!("could not start Node.js: {error}"))?;
    reporter.send(&worker::Order::Prepare {
        vitest: glob::slashes(vitest),
        options,
        merge: Some(files),
    });
    loop {
        match replies.recv().await.map(|(_, reply)| reply) {
            Some(worker::Reply::Output { stream, text }) => say(Event::Log {
                stream,
                text,
                file: None,
            }),
            Some(worker::Reply::Covered { passed }) => return Ok(passed),
            Some(worker::Reply::Broken { message }) => return Err(message),
            Some(worker::Reply::Exited) | None => {
                return Err("the coverage report ended too early".into());
            }
            Some(_) => {}
        }
    }
}

/// Starts the engine on its own thread, because compiling must not stop the interface.
pub fn start(root: &Path, settings: Settings) -> Handle {
    let (commands, mut orders) = mpsc::unbounded_channel();
    let (sender, outputs) = mpsc::unbounded_channel();
    let root = root.to_owned();
    let closed = Arc::new(AtomicBool::new(false));
    let stop = closed.clone();
    let (alive, ended) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the system can start an async runtime");
        let result = runtime.block_on(async {
            let root = real_path(&root).map_err(|error| error.to_string())?;
            let new = session::Session::new(root, settings, sender.clone(), stop).await?;
            // It already said why it cannot run.
            let Some(mut session) = new else {
                return Ok(());
            };
            let result = session.serve(&mut orders).await;
            // Vitest takes over, so what the setup started must end first.
            if result.is_err() {
                session.stop_setup(&mut orders).await;
            }
            result
        });
        if let Err(reason) = result {
            let _ = sender.send(Output::Unsupported(reason));
        }
        // Workers that ignore the end of their input must not hold this thread.
        runtime.shutdown_background();
        drop(alive);
    });
    Handle {
        commands,
        outputs,
        closed,
        ended,
    }
}
