//! One Node process that runs test files.

use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{BuildHasher, Hasher},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Instant,
};

use milon_protocol::{Event, FileId, Stream, TestError, UnhandledError};
use rustc_hash::{FxBuildHasher, FxHashMap};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::mpsc,
};

use crate::{config::Silent, graph::Module, pack, probe};

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Order<'a> {
    Init {
        worker: usize,
        root: String,
        vitest: String,
        major: u32,
        environment: &'a str,
        /// The file of the environment, when it is one of the packages.
        environment_package: Option<&'a str>,
        config: &'a str,
        packages: &'a Path,
        /// Variables that `globalSetup` changed.
        env: &'a BTreeMap<String, Option<String>>,
        /// What `inject` returns.
        provided: &'a str,
        bail: usize,
        /// Whether `Done` lists what the file used. The list is long in a large project.
        tells_uses: bool,
        silent: Silent,
        /// Where the coverage of each file goes, when it is measured.
        coverage: Option<&'a Path>,
    },
    Run {
        file: &'a FileId,
        path: &'a str,
        modules: Vec<&'a Module>,
        environment_options: Option<serde_json::Value>,
        tags: Vec<String>,
        pattern: Option<&'a str>,
        /// Only the tests on these lines, or all of them.
        lines: Vec<u32>,
        update: bool,
    },
    Answer {
        question: u64,
        modules: Vec<&'a Module>,
        target: Option<String>,
    },
    /// How many tests failed in this run, as far as the workers said.
    Failures {
        question: u64,
        failures: usize,
    },
    /// These files changed on disk.
    Forget {
        ids: &'a [String],
    },
    Cancel,
    /// Leave the debugger and end.
    Close,
    SavePackages,
    /// For the processes that read the config again, `coverage.mjs` and `logs.mjs`.
    Prepare {
        options: &'a serde_json::Map<String, serde_json::Value>,
        /// Only makes one report of these files.
        merge: Option<&'a [PathBuf]>,
    },
    /// Asks `logs.mjs` about one log.
    Log {
        stream: Stream,
        text: String,
    },
    Report {
        measured: &'a [serde_json::Value],
        /// A file with the code that ran.
        sources: &'a Path,
        all_files: bool,
        failed: bool,
        /// Keeps the result here, for `Prepare::merge`.
        file: Option<&'a Path>,
    },
}

/// What a test file loaded.
#[derive(Debug, Deserialize)]
pub struct Used {
    /// Modules that milon compiled, by id.
    pub modules: Vec<String>,
    /// Others whose content counts, such as the snapshots of `toMatchFileSnapshot`.
    pub files: BTreeSet<String>,
    /// It also used something that nobody can follow.
    pub unclear: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Ready {
        /// It found the packages already compiled by V8.
        compiled: bool,
    },
    Event {
        event: Event,
    },
    Unhandled {
        error: UnhandledError,
    },
    Load {
        id: String,
        importer: Option<String>,
        question: u64,
    },
    /// A test failed, and `bail` needs to know how many did before.
    Failures {
        question: u64,
    },
    /// That was the last failure that `bail` allows.
    Bail,
    /// The coverage of one test file, for the provider.
    Measured {
        measured: serde_json::Value,
    },
    /// The coverage report is done. A missed threshold does not pass.
    Covered {
        passed: bool,
    },
    /// Whether to show the log that waits the longest.
    Shown {
        shown: bool,
        /// `onConsoleLog` failed.
        #[serde(default)]
        error: Option<TestError>,
    },
    /// The file was cut short, so it has no result.
    Cut,
    Done {
        memory: u64,
        /// Something the file changed could not be put back.
        dirty: bool,
        uses: Option<Used>,
    },
    Saved,
    /// A test uses something that only Vitest has.
    Unfit {
        what: String,
    },
    /// The worker itself failed, not a test.
    Broken {
        message: String,
    },
    Output {
        stream: Stream,
        text: String,
    },
    #[serde(skip)]
    Exited,
    /// These come from the `globalSetup` process, see `setup.rs`.
    Setup {
        env: BTreeMap<String, Option<String>>,
        provided: BTreeMap<String, String>,
    },
    SetupFailed {
        name: String,
        message: String,
    },
    /// The setup uses something that only Vitest has.
    SetupUnfit {
        what: String,
    },
    #[serde(skip)]
    HostExited {
        clean: bool,
    },
}

pub struct Job {
    pub file: FileId,
    pub started: Instant,
}

pub struct Worker {
    pub id: usize,
    /// Which project and environment it can run.
    pub kind: (usize, String),
    pub ready: bool,
    /// Whether it got its `Init`.
    pub told: bool,
    pub job: Option<Job>,
    /// What it already has. The address changes when a file is compiled again.
    pub sent: FxHashMap<String, Arc<Module>>,
    orders: mpsc::UnboundedSender<Vec<u8>>,
    child: Child,
    #[cfg(unix)]
    group: Option<nix::unistd::Pid>,
}

/// What runs the test files, and the parts that it imports.
pub const RUNNER: &[(&str, &str)] = &[
    ("start.mjs", include_str!("start.mjs")),
    ("worker.mjs", include_str!("worker.mjs")),
    ("runtime/automock.mjs", include_str!("runtime/automock.mjs")),
    ("runtime/chai.mjs", include_str!("runtime/chai.mjs")),
    ("runtime/console.mjs", include_str!("runtime/console.mjs")),
    ("runtime/diff.mjs", include_str!("runtime/diff.mjs")),
    (
        "runtime/environment.mjs",
        include_str!("runtime/environment.mjs"),
    ),
    ("runtime/equals.mjs", include_str!("runtime/equals.mjs")),
    ("runtime/expect.mjs", include_str!("runtime/expect.mjs")),
    ("runtime/fixtures.mjs", include_str!("runtime/fixtures.mjs")),
    ("runtime/index.mjs", include_str!("runtime/index.mjs")),
    ("runtime/leaks.mjs", include_str!("runtime/leaks.mjs")),
    ("runtime/modules.mjs", include_str!("runtime/modules.mjs")),
    ("runtime/pretty.mjs", include_str!("runtime/pretty.mjs")),
    ("runtime/runner.mjs", include_str!("runtime/runner.mjs")),
    ("runtime/snapshot.mjs", include_str!("runtime/snapshot.mjs")),
    ("runtime/spy.mjs", include_str!("runtime/spy.mjs")),
    ("runtime/stacks.mjs", include_str!("runtime/stacks.mjs")),
    ("runtime/timers.mjs", include_str!("runtime/timers.mjs")),
    ("runtime/vi.mjs", include_str!("runtime/vi.mjs")),
];

/// What reads the config, and what works with it, each in a process of its own.
const HELPERS: &[(&str, &str)] = &[
    ("config.mjs", include_str!("config.mjs")),
    (
        "probe.mjs",
        concat!(include_str!("reports.mjs"), include_str!("probe.mjs")),
    ),
    ("setup.mjs", include_str!("setup.mjs")),
    ("vite.mjs", include_str!("vite.mjs")),
    ("logs.mjs", include_str!("logs.mjs")),
    ("coverage.mjs", include_str!("coverage.mjs")),
];

/// The code of one of them.
pub fn code_of(helper: &str) -> &'static str {
    HELPERS
        .iter()
        .find(|(name, _)| *name == helper)
        .map_or("", |(_, code)| code)
}

/// The file of one of them.
pub fn helper(cache: &Path, name: &str) -> io::Result<PathBuf> {
    Ok(scripts(cache, HELPERS)?.with_file_name(name))
}

/// Puts files of milon in a folder of their own, and returns the first one. As an argument the
/// code would not fit: Windows allows 32767 characters.
pub fn scripts(cache: &Path, files: &[(&str, &str)]) -> io::Result<PathBuf> {
    let mut hasher = FxBuildHasher.build_hasher();
    for (name, code) in files {
        hasher.write(name.as_bytes());
        hasher.write(code.as_bytes());
    }
    let folder = cache.join(format!("worker-{:016x}", hasher.finish()));
    // Also when every file is there, because it refuses a folder of another user.
    probe::create_folder(&folder)?;
    for (name, code) in files {
        let path = folder.join(name);
        // Node.js runs these files, so their names alone are not enough.
        if !std::fs::read(&path).is_ok_and(|old| old == code.as_bytes()) {
            probe::create_folder(path.parent().unwrap_or(&folder))?;
            pack::write(&path, code.as_bytes())?;
        }
    }
    Ok(folder.join(files[0].0))
}

/// What the project says about the processes that run its tests.
#[derive(Default)]
pub struct Node<'a> {
    pub env: Option<&'a BTreeMap<String, Option<String>>>,
    pub exec_argv: &'a [String],
    pub thread: bool,
}

impl Worker {
    pub fn start(
        id: usize,
        kind: (usize, String),
        root: &Path,
        node: &Node<'_>,
        script: &Path,
        replies: &mpsc::UnboundedSender<(usize, Reply)>,
    ) -> io::Result<Self> {
        let mut command = Command::new("node");
        command.args(node.exec_argv);
        if node.thread {
            command.args(["--input-type=module", "--eval", include_str!("thread.mjs")]);
        }
        command
            .arg(script)
            .current_dir(root)
            .env("TEST", "true")
            .env("VITEST", "true")
            .env("VITEST_MODE", "RUN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if std::env::var_os("NODE_ENV").is_none() {
            command.env("NODE_ENV", "test");
        }
        for (name, value) in node.env.into_iter().flatten() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        // Tests can start processes of their own, and they must end with the worker.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x0000_0200); // CREATE_NEW_PROCESS_GROUP
        let mut child = command.spawn()?;
        #[cfg(windows)]
        job::keep(&child);
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let (orders, mut waiting) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(line) = waiting.recv().await {
                if stdin.write_all(&line).await.is_err() {
                    return;
                }
            }
        });
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        tokio::spawn(read(id, stdout, Stream::Stdout, replies.clone()));
        tokio::spawn(read(id, stderr, Stream::Stderr, replies.clone()));
        Ok(Self {
            #[cfg(unix)]
            group: child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .map(nix::unistd::Pid::from_raw),
            id,
            kind,
            ready: false,
            told: false,
            job: None,
            sent: FxHashMap::default(),
            orders,
            child,
        })
    }

    pub fn send(&self, order: &Order) {
        let mut line = serde_json::to_vec(order).expect("orders are valid JSON");
        line.push(b'\n');
        // A dead worker reports itself with `Exited`.
        let _ = self.orders.send(line);
    }

    /// Picks what the worker does not have yet, and notes that it will.
    pub fn missing<'a>(
        &mut self,
        modules: impl Iterator<Item = &'a Arc<Module>>,
    ) -> Vec<&'a Module> {
        modules
            .filter(|module| {
                let known = self
                    .sent
                    .get(&module.id)
                    .is_some_and(|old| Arc::ptr_eq(old, module));
                if !known {
                    self.sent.insert(module.id.clone(), Arc::clone(module));
                }
                !known
            })
            .map(Arc::as_ref)
            .collect()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

pub(crate) async fn read(
    worker: usize,
    source: impl AsyncRead + Unpin,
    stream: Stream,
    replies: mpsc::UnboundedSender<(usize, Reply)>,
) {
    let mut reader = BufReader::new(source);
    let mut buffer = Vec::new();
    while let Ok(1..) = {
        buffer.clear();
        reader.read_until(b'\n', &mut buffer).await
    } {
        let text = String::from_utf8_lossy(&buffer);
        let line = text.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            continue;
        }
        let reply = match line.strip_prefix('\u{1e}') {
            Some(message) if stream == Stream::Stdout => serde_json::from_str(message)
                .unwrap_or_else(|error| Reply::Broken {
                    message: format!("unreadable message: {error}"),
                }),
            _ => Reply::Output {
                stream,
                text: line.to_owned(),
            },
        };
        if replies.send((worker, reply)).is_err() {
            return;
        }
    }
    // The `globalSetup` process reports its exit by itself.
    if stream == Stream::Stdout && worker != crate::setup::HOST {
        let _ = replies.send((worker, Reply::Exited));
    }
}

/// Windows ends the workers when milon is gone, also when milon had no chance to do it.
#[cfg(windows)]
mod job {
    use std::{mem::size_of, ptr::null, sync::LazyLock};

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// Never closed here, so Windows closes it with milon. A number, because threads cannot
    /// share a pointer.
    static JOB: LazyLock<usize> = LazyLock::new(|| {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `limits` is what this class of information needs, and it outlives the call.
        unsafe {
            let job = CreateJobObjectW(null(), null());
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            job as usize
        }
    });

    /// Without a job the worker runs all the same, so errors are ignored.
    pub fn keep(child: &tokio::process::Child) {
        if let Some(process) = child.raw_handle() {
            // SAFETY: `child` keeps its handle open during the call.
            unsafe { AssignProcessToJobObject(*JOB as _, process) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_that_something_changed_is_written_again() {
        let cache = std::env::temp_dir().join(format!("milon-script-{}", std::process::id()));
        let path = scripts(&cache, &[("a.mjs", "the code")]).unwrap();
        std::fs::write(&path, "other code").unwrap();
        let again = scripts(&cache, &[("a.mjs", "the code")]).unwrap();
        let text = std::fs::read_to_string(&again).unwrap();
        std::fs::remove_dir_all(&cache).unwrap();
        assert_eq!((again, text.as_str()), (path, "the code"));
    }
}
