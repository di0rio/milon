//! Decides what runs, where and when.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, atomic::AtomicBool},
    time::{Duration, Instant},
};

use milon_protocol::{
    Command, Event, FileId, Outcome, PROTOCOL_VERSION, Settings, Shard, Status, Stream, TestError,
    Timings, UnhandledError,
};
use rayon::prelude::*;
use regex::Regex;
use rustc_hash::FxHashSet;
use sha1::{Digest, Sha1};
use tokio::sync::mpsc;

use crate::{
    config::{Config, Left, Project},
    glob::{Matcher, join, relative, slashes},
    graph::{Graph, Module},
    pack,
    probe::{self, Failure},
    resolve::{PackageResolver, Target},
    seen::{self, Mocks, Seen, Uses},
    setup::{HOST, Host, Setup},
    transform::{self, Request},
    vite::Vite,
    watch::Watcher,
    worker::{self, Job, Order, Reply, Used, Worker},
};

pub enum Output {
    Event(Event),
    /// The project uses something this engine does not have. Nothing ran yet.
    Unsupported(String),
    /// Vitest has to run this, next to this engine. Comes before the run starts.
    Left(Left),
    /// The teardown of `globalSetup` failed or did not end.
    ShutdownFailed,
}

/// How long a cancelled test can take to end by itself.
const CANCEL_GRACE: Duration = Duration::from_secs(1);

/// Workers kept between runs. Each one holds jsdom and the packages in memory.
const IDLE_WORKERS: usize = 4;

/// Editors write a file in several steps.
const SETTLE: Duration = Duration::from_millis(40);

const DOM: [&str; 2] = ["jsdom", "happy-dom"];

/// About what a worker needs before its first test.
const WORKER_START_MS: f64 = 300.0;

/// Above this, a worker is replaced, because some package keeps memory between files.
const MAX_WORKER_BYTES: u64 = 1_500_000_000;

/// `Math.sin` with this is what Vitest mixes files with.
fn random(seed: f64) -> f64 {
    let x = seed.sin() * 10_000.0;
    x - x.floor()
}

/// The same order as Vitest for the same seed.
fn shuffle(plan: &mut [Planned], mut seed: f64) {
    for last in (0..plan.len()).rev() {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        plan.swap(last, (random(seed) * (last + 1) as f64) as usize);
        seed += 1.0;
    }
}

/// The logs that wait for `onConsoleLog`, and everything that happened after them.
#[derive(Default)]
struct Logs {
    /// Runs `logs.mjs` from the first log on.
    filter: Option<Worker>,
    /// With `true`, the next answer is about this one.
    held: VecDeque<(Event, bool)>,
}

/// Where a file runs: a project and an environment such as `jsdom`.
type Kind = (usize, String);

#[derive(Clone)]
struct Planned {
    file: FileId,
    path: String,
    kind: Kind,
    options: Option<serde_json::Value>,
    tags: Vec<String>,
}

struct Run {
    started: Instant,
    queue: VecDeque<Planned>,
    failed: bool,
    /// How many tests failed, for `bail`.
    failures: usize,
    errors: Vec<UnhandledError>,
    update: bool,
    /// There was no file to run.
    empty: bool,
    /// No filter left anything out, so files without a test count as not covered.
    all_files: bool,
    /// The tests are done, and the coverage report is not.
    reporting: bool,
    /// Set when the user cancelled. Whatever still runs then is killed.
    stop_at: Option<Instant>,
}

struct Coverage {
    /// Holds what the workers measured until the report is done.
    folder: PathBuf,
    /// Runs `coverage.mjs`.
    reporter: Option<Worker>,
    measured: Vec<serde_json::Value>,
}

impl Drop for Coverage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

struct Selection {
    filters: Vec<String>,
    changed: Option<Vec<String>>,
    pattern: Option<String>,
}

/// Splits `a.test.ts:12`.
fn with_line(filter: &str) -> Option<(&str, u32)> {
    let (path, line) = filter.trim_start_matches("./").rsplit_once(':')?;
    Some((path, line.parse().ok()?))
}

/// As in Vitest, without looking at the case.
fn contains(shown: &str, filter: &str) -> bool {
    let filter = filter.trim_start_matches("./").to_lowercase();
    shown.to_lowercase().contains(&filter)
}

impl Selection {
    fn includes(&self, shown: &str) -> bool {
        self.filters.is_empty()
            || self.filters.iter().any(|filter| match with_line(filter) {
                Some((path, _)) => shown == path,
                None => contains(shown, filter),
            })
    }

    /// Empty when all tests of the file run.
    fn lines(&self, shown: &str) -> Vec<u32> {
        let mut lines = Vec::new();
        for filter in &self.filters {
            match with_line(filter) {
                Some((path, line)) if shown == path => lines.push(line),
                None if contains(shown, filter) => return vec![],
                _ => {}
            }
        }
        lines
    }
}

pub struct Session {
    root: PathBuf,
    cache: PathBuf,
    settings: Settings,
    config: Config,
    matchers: Vec<Arc<Matcher>>,
    /// Finds the type tests of each project that has them.
    types: Vec<Option<Arc<Matcher>>>,
    graphs: BTreeMap<(usize, bool), Graph>,
    packages: PathBuf,
    workers: Vec<Worker>,
    next_worker: usize,
    sender: mpsc::UnboundedSender<(usize, Reply)>,
    replies: mpsc::UnboundedReceiver<(usize, Reply)>,
    outputs: mpsc::UnboundedSender<Output>,
    run: Option<Run>,
    selection: Selection,
    /// Every test file seen, to know what a change affects.
    known: BTreeMap<FileId, Planned>,
    failed: BTreeSet<FileId>,
    /// What each file used that its code does not show.
    uses: BTreeMap<FileId, Uses>,
    /// Files that changed but that no test loads.
    unused: FxHashSet<String>,
    durations: BTreeMap<String, f64>,
    shard_times: Times,
    /// Present with `--since-last-run`, when milon can tell what changed.
    seen: Option<Seen>,
    /// The files of this run that passed, with what `outside` said when each one ended.
    passed: BTreeMap<FileId, Option<String>>,
    watcher: Option<Watcher>,
    /// Present when it is measured.
    coverage: Option<Coverage>,
    /// There are tests, but `selection.changed` can leave out all of them.
    unaffected: bool,
    /// The config on disk does not load, so `config` is an older one.
    broken: bool,
    /// The packages that V8 compiled are on disk, for the Node.js in use.
    compiled: bool,
    /// The worker that is saving the compiled packages.
    saving: Option<usize>,
    /// Runs `globalSetup`, and its teardown at the end.
    host: Option<Host>,
    setup: Option<Setup>,
    /// The copies of [`DOM`] that Vitest finds, once a test needs them.
    dom: BTreeMap<&'static str, String>,
    logs: RefCell<Logs>,
    vite: Vite,
    left: Option<Left>,
    /// Orders that arrived during a teardown.
    later: VecDeque<Command>,
}

fn has_dom(environment: &str) -> bool {
    DOM.contains(&environment)
}

fn matchers(config: &Config) -> Result<Vec<Arc<Matcher>>, String> {
    config
        .projects
        .iter()
        .map(|project| {
            let Project {
                dir,
                include,
                exclude,
                include_source,
                ..
            } = project;
            Matcher::new(dir, include, exclude, include_source).map(Arc::new)
        })
        .collect::<Result<_, _>>()
        .map_err(|glob| format!("the file pattern {glob}"))
}

fn type_matchers(config: &Config) -> Result<Vec<Option<Arc<Matcher>>>, String> {
    let projects = config.projects.iter();
    projects
        .map(|project| {
            let types = project.types.as_ref();
            types
                .map(|it| Matcher::new(&project.dir, &it.include, &it.exclude, &[]).map(Arc::new))
                .transpose()
        })
        .collect::<Result<_, _>>()
        .map_err(|glob| format!("the file pattern {glob}"))
}

/// The file's own `@vitest-environment` comment wins over the config.
fn environment_of(text: &str, project: &Project) -> (String, Option<serde_json::Value>) {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"@(?:vitest|jest)-environment\s+([\w./-]+)").unwrap());
    static OPTIONS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"@(?:vitest|jest)-environment-options\s+(.+)").unwrap());
    let name = NAME
        .captures(text)
        .map_or_else(|| project.environment.clone(), |found| found[1].to_owned());
    let options = OPTIONS.captures(text).and_then(|found| {
        let options = serde_json::from_str::<serde_json::Value>(
            found[1].trim().trim_end_matches("*/").trim(),
        )
        .ok()?;
        let key = if name == "happy-dom" {
            "happyDOM"
        } else {
            &name
        };
        Some(serde_json::json!({ key: options }))
    });
    (name, options)
}

/// What `@module-tag` comments give to every test of the file.
fn tags_of(text: &str) -> Vec<String> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?://|\*)\s*@module-tag\s+([\w/-]+)\b").unwrap());
    TAG.captures_iter(text)
        .map(|found| found[1].to_owned())
        .collect()
}

/// As the reports show it.
fn name_of(file: &FileId) -> String {
    match &file.project {
        Some(project) => format!("[{project}] {}", file.path),
        None => file.path.clone(),
    }
}

/// How many milliseconds each file takes, by its name in the reports.
type Times = BTreeMap<String, u64>;

/// Splits like Vitest, by the hash of the path: every machine gets the same answer without
/// knowing how long the files take. With `times`, which must be the same for all of them, the
/// longest files are given away first, each to the part with the least to do.
/// `vitest_adapter.mjs` has the same code, because one part can need Vitest's own engine while
/// the others do not.
fn take_shard(plan: &mut Vec<Planned>, Shard { index, count }: Shard, times: &Times) {
    plan.sort_by_cached_key(|it| {
        let hash = Sha1::digest(format!("/{}", it.file.path));
        (hash, it.file.project.clone())
    });
    if !times.is_empty() {
        let mut known: Vec<_> = times.values().copied().collect();
        known.sort_unstable();
        // For a new file. No file is free, or one part would get all the quick ones.
        let usual = known[known.len() / 2];
        let mut order: Vec<_> = plan
            .iter()
            .enumerate()
            .map(|(at, it)| {
                (
                    times
                        .get(&name_of(&it.file))
                        .copied()
                        .unwrap_or(usual)
                        .max(1),
                    at,
                )
            })
            .collect();
        order.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
        let mut parts = vec![0; count];
        let mut mine = BTreeSet::new();
        for (time, at) in order {
            let least = (0..count).min_by_key(|part| parts[*part]).unwrap_or(0);
            parts[least] += time;
            if least == index - 1 {
                mine.insert(at);
            }
        }
        let mut at = 0..;
        plan.retain(|_| at.next().is_some_and(|at| mine.contains(&at)));
        return;
    }
    let (size, larger) = (plan.len() / count, plan.len() % count);
    let start = |index: usize| index * size + index.min(larger);
    plan.truncate(start(index));
    plan.drain(..start(index - 1));
}

/// What the config is read with, and cached for.
fn json(options: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut options = options.clone();
    // Only the report needs it. Here, `--changed` would throw away the cache of other runs.
    if let Some(coverage) = options
        .get_mut("coverage")
        .and_then(|it| it.as_object_mut())
    {
        coverage.remove("changed");
        if coverage.is_empty() {
            options.remove("coverage");
        }
    }
    serde_json::to_string(&options).expect("options are valid JSON")
}

impl Session {
    pub async fn new(
        root: PathBuf,
        settings: Settings,
        outputs: mpsc::UnboundedSender<Output>,
        closed: Arc<AtomicBool>,
    ) -> Result<Option<Self>, String> {
        let cache = probe::cache_folder(&root);
        let options = json(&settings.options);
        let mut config = match probe::read(&root, &cache, &options).await {
            Ok(config) => config,
            // Vitest would only fail in the same way, so there is no fallback.
            Err(Failure::Invalid(message)) => {
                let _ = outputs.send(Output::Event(Event::Fatal { message }));
                return Ok(None);
            }
            Err(Failure::Unsupported(reason) | Failure::Broken(reason)) => return Err(reason),
        };
        let left = config.split(&settings)?;
        if let Some(left) = &left {
            let _ = outputs.send(Output::Left(left.clone()));
        }
        let measures = !settings.watch && (settings.coverage || config.coverage);
        if measures {
            if let Some(blocker) = &config.coverage_blocker {
                return Err(blocker.clone());
            }
            const PROVIDER: &str = "@vitest/coverage-v8";
            let vitest = config.vitest.join("dist/index.js");
            let resolver = PackageResolver::default();
            if resolver
                .resolve(&vitest, Request::Import, PROVIDER)
                .is_none()
            {
                // Vitest explains how to install it.
                return Err(format!("coverage without {PROVIDER}"));
            }
        }
        if settings.watch && config.watch_patterns {
            return Err("watchTriggerPatterns".into());
        }
        let matchers = matchers(&config)?;
        let types = if settings.without_types {
            config.projects.iter().map(|_| None).collect()
        } else {
            type_matchers(&config)?
        };
        let shard_times = match &settings.shard_times {
            Some(path) => fs::read(path)
                .ok()
                .and_then(|text| serde_json::from_slice(&text).ok())
                .ok_or_else(|| format!("times in {} that cannot be read", path.display()))?,
            None => Times::new(),
        };
        let durations = fs::read(cache.join("durations.json"))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        let (sender, replies) = mpsc::unbounded_channel();
        let vite = Vite::new(&root, &cache, &settings.options, closed);
        Ok(Some(Self {
            coverage: measures.then(|| Coverage {
                folder: cache.join(format!("coverage-{}", std::process::id())),
                reporter: None,
                measured: vec![],
            }),
            watcher: settings.watch.then(Watcher::default),
            root,
            cache,
            settings,
            config,
            matchers,
            types,
            graphs: BTreeMap::new(),
            packages: PathBuf::new(),
            workers: Vec::new(),
            next_worker: 1,
            sender,
            replies,
            outputs,
            run: None,
            selection: Selection {
                filters: vec![],
                changed: None,
                pattern: None,
            },
            known: BTreeMap::new(),
            failed: BTreeSet::new(),
            uses: BTreeMap::new(),
            unused: FxHashSet::default(),
            durations,
            shard_times,
            seen: None,
            passed: BTreeMap::new(),
            unaffected: false,
            broken: false,
            compiled: false,
            saving: None,
            host: None,
            setup: None,
            dom: BTreeMap::new(),
            logs: RefCell::default(),
            vite,
            left,
            later: VecDeque::new(),
        }))
    }

    fn emit(&self, event: Event) {
        let held = &mut self.logs.borrow_mut().held;
        if held.is_empty() {
            let _ = self.outputs.send(Output::Event(event));
        } else {
            held.push_back((event, false));
        }
    }

    /// Shows a log when `onConsoleLog` agrees. What comes later waits too, to stay in order.
    fn emit_log(&mut self, event: Event) -> Result<(), String> {
        let (true, Event::Log { stream, text, .. }) = (self.config.filters_logs, &event) else {
            self.emit(event);
            return Ok(());
        };
        if self.logs.borrow().filter.is_none() {
            let id = self.next_worker;
            self.next_worker += 1;
            let filter = self.start_helper(id, "logs.mjs")?;
            self.logs.borrow_mut().filter = Some(filter);
        }
        let mut logs = self.logs.borrow_mut();
        if let Some(filter) = &logs.filter {
            filter.send(&Order::Log {
                stream: *stream,
                // The test wrote whole lines.
                text: format!("{text}\n"),
            });
        }
        logs.held.push_back((event, true));
        Ok(())
    }

    fn filter_said(&mut self, reply: Reply) {
        let mut logs = self.logs.borrow_mut();
        let mut answer = match reply {
            Reply::Shown { shown, error } => {
                if let Some(error) = error {
                    let error = UnhandledError { path: None, error };
                    // The run of this log can have ended, with its result still behind the log.
                    let ended = logs.held.iter_mut().find_map(|(event, _)| match event {
                        Event::RunFinished {
                            outcome, errors, ..
                        } => Some((outcome, errors)),
                        _ => None,
                    });
                    if let Some((outcome, errors)) = ended {
                        errors.push(error);
                        if *outcome == Outcome::Passed && !self.config.ignores_errors() {
                            *outcome = Outcome::Failed;
                        }
                    } else if let Some(run) = &mut self.run {
                        run.errors.push(error);
                    }
                }
                Some(shown)
            }
            // Better too many logs than none.
            Reply::Exited | Reply::Broken { .. } => {
                logs.filter = None;
                for (_, asked) in &mut logs.held {
                    *asked = false;
                }
                None
            }
            Reply::Output { stream, text } => {
                let _ = self.outputs.send(Output::Event(Event::Log {
                    stream,
                    text,
                    file: None,
                }));
                return;
            }
            _ => return,
        };
        while let Some((_, asked)) = logs.held.front() {
            let shown = if *asked { answer.take() } else { Some(true) };
            let Some(shown) = shown else { return };
            if let Some((event, _)) = logs.held.pop_front()
                && shown
            {
                let _ = self.outputs.send(Output::Event(event));
            }
        }
    }

    /// A process that reads the config again.
    fn start_helper(&self, id: usize, name: &str) -> Result<Worker, String> {
        let script = worker::helper(&self.cache, name)
            .map_err(|error| format!("a cache folder that cannot be written ({error})"))?;
        let kind = (0, "helper".to_owned());
        let helper = Worker::start(
            id,
            kind,
            &self.root,
            &worker::Node::default(),
            &script,
            &self.sender,
        )
        .map_err(|error| format!("Node.js did not start ({error})"))?;
        helper.send(&Order::Prepare {
            options: &self.settings.options,
            merge: None,
        });
        Ok(helper)
    }

    /// Returns when milon asks to stop or is gone. `Err` means that the project needs Vitest.
    pub async fn serve(
        &mut self,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), String> {
        self.emit(Event::Ready {
            protocol: PROTOCOL_VERSION,
            engine: "milon".into(),
            engine_version: env!("CARGO_PKG_VERSION").into(),
            reports: self.config.reports.clone(),
        });
        if self.config.coverage && self.settings.watch {
            self.emit(Event::Warning {
                message: "Coverage is measured only by `milon run`.".into(),
            });
        }
        loop {
            let stop_at = self.run.as_ref().and_then(|run| run.stop_at);
            tokio::select! {
                command = async {
                    match self.later.pop_front() {
                        Some(command) => Some(command),
                        None => commands.recv().await,
                    }
                } => match command {
                    Some(Command::Run { files, filters, changed, name_pattern, update }) => {
                        let filters = filters.iter().map(|it| self.local(it)).collect();
                        self.selection = Selection { filters, changed, pattern: name_pattern };
                        self.abandon();
                        let complete = files.is_empty();
                        let plan = self.plan(&files)?;
                        self.start(plan, complete, update)?;
                    }
                    Some(Command::UpdateSnapshots) => {
                        self.abandon();
                        let plan = self.failed.iter().filter_map(|file| self.known.get(file).cloned()).collect();
                        self.start(plan, false, true)?;
                    }
                    Some(Command::Cancel) => self.cancel(),
                    Some(Command::Shutdown) => {
                        self.finish_saving(commands).await;
                        self.stop_setup(commands).await;
                        return Ok(());
                    }
                    // milon is gone, so nothing is worth waiting for.
                    None => return Ok(()),
                },
                Some((worker, reply)) = self.replies.recv() => self.receive(worker, reply)?,
                changes = async { self.watcher.as_mut().unwrap().changes(SETTLE).await }, if self.watcher.is_some() => {
                    self.changed(changes, commands).await?;
                }
                () = async { tokio::time::sleep_until(stop_at.unwrap().into()).await }, if stop_at.is_some() => {
                    self.abandon();
                }
            }
        }
    }

    /// A filter as the paths of the project are written: relative and with `/`.
    fn local(&self, filter: &str) -> String {
        let filter = slashes(Path::new(filter));
        let filter = filter.as_str();
        let (path, line) = match with_line(filter) {
            Some((path, line)) => (path, format!(":{line}")),
            None => (filter, String::new()),
        };
        if !Path::new(path).is_absolute() {
            return filter.to_owned();
        }
        let path = crate::real_path(Path::new(path)).unwrap_or_else(|_| path.into());
        relative(&self.root, &path) + &line
    }

    fn plan(&mut self, files: &[FileId]) -> Result<Vec<Planned>, String> {
        let mut plan = Vec::new();
        for (index, project) in self.config.projects.iter().enumerate() {
            let paths = if files.is_empty() {
                self.matchers[index].find_all()
            } else {
                files
                    .iter()
                    .filter(|file| file.project == project.name)
                    .map(|file| join(&self.root, &file.path))
                    .filter(|path| path.is_file())
                    .collect()
            };
            for path in paths {
                let shown = relative(&self.root, &path);
                if files.is_empty() && !self.selection.includes(&shown) {
                    continue;
                }
                plan.push(Self::planned(index, project, &path, shown)?);
            }
        }
        self.unaffected = false;
        if files.is_empty()
            && !plan.is_empty()
            && let Some(changed) = self.selection.changed.clone()
        {
            self.unaffected = true;
            self.keep_affected(&mut plan, &changed)?;
        }
        if files.is_empty() && !plan.is_empty() && self.settings.since_last_run {
            self.unaffected = true;
            self.leave_seen(&mut plan)?;
        }
        if files.is_empty() {
            self.leave_types(&mut plan)?;
        }
        Ok(plan)
    }

    /// Takes the part of `plan` for this machine, and starts Vitest when type tests need it.
    fn leave_types(&mut self, plan: &mut Vec<Planned>) -> Result<(), String> {
        let mut types = Vec::new();
        for (index, matcher) in self.types.iter().enumerate() {
            let project = &self.config.projects[index];
            for path in matcher.iter().flat_map(Matcher::find_all) {
                let shown = relative(&self.root, &path);
                // Both results would have the same name.
                if self.matchers[index].has_tests(&path) {
                    return Err(format!("{shown}, which is both a test and a type test"));
                }
                if self.selection.includes(&shown) {
                    types.push(Planned {
                        file: FileId {
                            path: shown,
                            project: project.name.clone(),
                        },
                        path: slashes(&path),
                        kind: (index, String::new()),
                        options: None,
                        tags: vec![],
                    });
                }
            }
        }
        // Only Vitest knows which type tests a change reaches, and the parts count only those.
        if self.selection.changed.is_some() && self.settings.shard.is_some() && !types.is_empty() {
            return Err("type tests with both --changed and --shard".into());
        }
        // They count for the parts too, as in Vitest.
        let is_type: BTreeSet<_> = types.iter().map(|it| it.file.clone()).collect();
        if let Some(shard) = self.settings.shard {
            plan.append(&mut types);
            take_shard(plan, shard, &self.shard_times);
            types = plan
                .extract_if(.., |it| is_type.contains(&it.file))
                .collect();
        }
        // While watching, the first one can still come.
        let watches = self.watcher.is_some() && self.types.iter().any(Option::is_some);
        if self.left.is_none() && (watches || !types.is_empty()) {
            self.left = Some(Left::Types);
            let _ = self.outputs.send(Output::Left(Left::Types));
        }
        Ok(())
    }

    fn planned(
        index: usize,
        project: &Project,
        path: &Path,
        shown: String,
    ) -> Result<Planned, String> {
        let text = crate::read_code(path).unwrap_or_default();
        let (environment, options) = environment_of(&text, project);
        if !has_dom(&environment) && environment != "node" {
            return Err(format!("the environment \"{environment}\""));
        }
        Ok(Planned {
            file: FileId {
                path: shown,
                project: project.name.clone(),
            },
            path: slashes(path),
            kind: (index, environment),
            options,
            tags: tags_of(&text),
        })
    }

    /// The first of `files` that the config says to run every test for. `**/package.json` is one of
    /// them, unless the config names others.
    fn decides_everything<'a>(
        &self,
        mut files: impl Iterator<Item = &'a String>,
    ) -> Result<Option<&'a String>, String> {
        let triggers = Matcher::new(Path::new(""), &self.config.rerun_triggers, &[], &[])
            .map_err(|glob| format!("the file pattern {glob}"))?;
        Ok(files.find(|file| triggers.is_test(file.trim_start_matches('/'))))
    }

    /// Leaves out the tests that would only do the same as when they last passed.
    fn leave_seen(&mut self, plan: &mut Vec<Planned>) -> Result<(), String> {
        let Some(config) = self.everything_else() else {
            self.emit(Event::Warning {
                message: "--since-last-run runs every test here: in a CI, and with a config that \
                          reads files or variables in its own way, milon keeps nothing between runs."
                    .into(),
            });
            return Ok(());
        };
        let mut seen = Seen::read(&self.cache, config);
        if self.selection.filters.is_empty() {
            seen.only(&plan.iter().map(|it| name_of(&it.file)).collect());
        }
        for it in plan.iter() {
            if let Some(uses) = seen.uses(&name_of(&it.file)) {
                self.uses.insert(it.file.clone(), uses.clone());
            }
        }
        self.load_graphs(plan)?;
        let mut mocks = Mocks::default();
        let same = plan.iter().map(|it| {
            let print = self.print(it, &self.outside(it), &mut mocks);
            print.is_some_and(|print| seen.is_same(&name_of(&it.file), &print))
        });
        let mut same: VecDeque<bool> = same.collect();
        plan.retain(|_| same.pop_front() != Some(true));
        self.seen = Some(seen);
        Ok(())
    }

    /// What decides about every test: the config, the packages, and the code of `globalSetup`.
    fn everything_else(&mut self) -> Option<String> {
        let config = self.config.fingerprint.clone()?;
        let setup = &self.config.global_setup;
        let project = Arc::new(self.config.projects.first()?.clone());
        // Of its own, because this code is not for the workers.
        let mut graph = Graph::new(project, false, None).ok()?;
        let entries: Vec<_> = setup.iter().map(|path| slashes(path)).collect();
        graph.load(entries.clone(), &mut self.vite).ok()?;
        let mut mocks = Mocks::default();
        // The ones of packages are in the root.
        let more = format!("{config} {} {:?}", seen::node()?, mocks.near(&self.root));
        Some(seen::print(&graph, entries, &more, &mut mocks))
    }

    /// Changes with the files that this one uses and milon does not compile.
    fn outside(&self, planned: &Planned) -> String {
        let snapshots = seen::snapshots(Path::new(&planned.path));
        let uses = self.uses.get(&planned.file);
        let files = uses.map(|it| seen::contents(&it.files));
        format!("{snapshots} {files:?}")
    }

    /// Changes when the tests of this file could end in another way.
    fn print(&self, planned: &Planned, outside: &str, mocks: &mut Mocks) -> Option<String> {
        let kind = (planned.kind.0, has_dom(&planned.kind.1));
        let Planned {
            kind: (_, environment),
            options,
            tags,
            ..
        } = planned;
        let more = format!("{environment} {options:?} {tags:?} {outside}");
        let entries = self.entries(planned);
        let graph = self.graphs.get(&kind)?;
        Some(seen::print(graph, entries, &more, mocks))
    }

    fn keep_seen(&mut self, errors: &[UnhandledError]) {
        let Some(mut seen) = self.seen.take() else {
            if !self.failed.is_empty() {
                Seen::forget(&self.cache, self.failed.iter().map(name_of));
            }
            return;
        };
        for file in &self.failed {
            seen.failed(&name_of(file));
        }
        // Some of their tests did not run.
        let partly = self.selection.pattern.is_some()
            || self
                .selection
                .filters
                .iter()
                .any(|it| with_line(it).is_some());
        // Nobody knows which file it came from.
        let unclear = errors.iter().any(|it| it.path.is_none());
        let mut mocks = Mocks::default();
        for (file, outside) in std::mem::take(&mut self.passed) {
            let name = name_of(&file);
            let uses = self.uses.get(&file).cloned().unwrap_or_default();
            if unclear
                || uses.unclear
                || errors.iter().any(|it| it.path.as_ref() == Some(&file.path))
            {
                seen.failed(&name);
            } else if !partly
                && let Some(outside) = outside
                && let Some(planned) = self.known.get(&file)
                // Again, because now it is known what it imported at run time.
                && let Some(print) = self.print(planned, &outside, &mut mocks)
            {
                seen.passed(name, print, uses);
            }
        }
        seen.write();
        self.seen = Some(seen);
    }

    /// Leaves out the tests that load none of the changed files.
    fn keep_affected(&mut self, plan: &mut Vec<Planned>, changed: &[String]) -> Result<(), String> {
        let of_config = changed.iter().find(|file| {
            let path = PathBuf::from(file);
            self.config.files.contains(&path) || self.config.global_setup.contains(&path)
        });
        if let Some(file) = of_config.or(self.decides_everything(changed.iter())?) {
            let file = relative(&self.root, Path::new(file));
            self.emit(Event::Warning {
                message: format!("{file} changed, so every test runs."),
            });
            return Ok(());
        }
        self.load_graphs(plan)?;
        let changed: FxHashSet<_> = changed.iter().cloned().collect();
        // One that no test loads can be new, and then a glob can find it.
        let came_or_went = changed.iter().any(|file| {
            !Path::new(file).exists() || !self.graphs.values().any(|graph| graph.knows(file))
        });
        let affected = self.affected(plan.iter(), &changed, came_or_went);
        plan.retain(|it| affected.contains(&it.file));
        Ok(())
    }

    /// The test files that load one of `files`. When some file came or went, also those that
    /// can find another one now.
    fn affected<'a>(
        &self,
        tests: impl Iterator<Item = &'a Planned>,
        files: &FxHashSet<String>,
        came_or_went: bool,
    ) -> BTreeSet<FileId> {
        let changed: BTreeMap<_, FxHashSet<&str>> = self
            .graphs
            .iter()
            .map(|(kind, graph)| {
                let incomplete = came_or_went.then(|| graph.incomplete());
                let files = files.iter().map(String::as_str);
                (
                    kind,
                    files.chain(incomplete.into_iter().flatten()).collect(),
                )
            })
            .collect();
        tests
            .filter(|it| {
                let kind = (it.kind.0, has_dom(&it.kind.1));
                let Some(graph) = self.graphs.get(&kind) else {
                    return false;
                };
                let changed = &changed[&kind];
                let loads = graph.reachable(self.entries(it));
                let mut loads = loads.iter().filter_map(|id| graph.get(id));
                loads.any(|module| module.depends_on(changed))
            })
            .map(|it| it.file.clone())
            .collect()
    }

    fn setup_files(&self, project: usize) -> impl Iterator<Item = String> + '_ {
        self.config.projects[project]
            .setup_files
            .iter()
            .map(|path| slashes(path))
    }

    /// Everything a test file is known to load.
    fn entries(&self, planned: &Planned) -> impl Iterator<Item = String> + '_ {
        self.setup_files(planned.kind.0)
            .chain([planned.path.clone()])
            .chain(
                self.uses
                    .get(&planned.file)
                    .into_iter()
                    .flat_map(|it| it.modules.iter().cloned()),
            )
    }

    fn start(
        &mut self,
        mut plan: Vec<Planned>,
        complete: bool,
        update: bool,
    ) -> Result<(), String> {
        if complete {
            self.known.clear();
        }
        // `/update` has nothing to do when nothing failed.
        let empty = plan.is_empty() && (complete || !update) && !self.unaffected;
        self.known
            .extend(plan.iter().map(|it| (it.file.clone(), it.clone())));
        // The slowest first, so none is left alone at the end. New files count as slow, and the
        // largest of them as the slowest, as in Vitest.
        plan.sort_by_cached_key(|it| {
            let time = self.durations.get(&it.file.path);
            let size = || fs::metadata(&it.path).map_or(0, |data| data.len());
            let guess = time.map_or_else(|| (true, size()), |time| (false, *time as u64));
            std::cmp::Reverse((self.failed.contains(&it.file), guess))
        });
        if let Some(seed) = self.config.seed.filter(|_| self.config.shuffles_files) {
            let name =
                |it: &Planned| (it.file.project.clone().unwrap_or_default(), it.path.clone());
            plan.sort_by_cached_key(name);
            shuffle(&mut plan, seed);
        }
        plan.sort_by_key(|it| self.group(it));

        // Node starts while Rust compiles.
        if !plan.is_empty() && self.workers.is_empty() {
            let first = self.group(&plan[0]);
            let files = plan.iter().filter(|it| self.group(it) == first);
            for _ in 0..self.limit(files.map(|it| (it.kind.0, &it.file))) {
                self.add_worker(plan[0].kind.clone())?;
            }
        }
        if !plan.is_empty() {
            self.start_reporter()?;
        }
        // It runs next to the workers, which wait for its answer.
        if !plan.is_empty()
            && !self.config.global_setup.is_empty()
            && self.host.is_none()
            && self.setup.is_none()
        {
            let watch = self.watcher.is_some();
            // While watching, a change can reach any project.
            let projects = (!watch).then(|| {
                let used: BTreeSet<_> = plan.iter().map(|it| it.kind.0).collect();
                used.iter()
                    .map(|&index| self.config.projects[index].name.as_deref().unwrap_or(""))
                    .collect()
            });
            self.host = Some(
                Host::start(
                    &self.root,
                    &self.cache,
                    watch,
                    projects,
                    &self.settings.options,
                    &self.sender,
                )
                .map_err(|error| format!("Node.js did not start ({error})"))?,
            );
        }
        // While watching, all files stay known, because a change can reach any of them.
        let everything: Vec<_> = if self.watcher.is_some() {
            self.known.values().cloned().collect()
        } else {
            plan.clone()
        };
        self.load_graphs(&everything)?;
        self.prepare_packages()?;
        if let Some(watcher) = &mut self.watcher {
            for (index, project) in self.config.projects.iter().enumerate() {
                watcher.follow(&project.root, &self.matchers[index]);
            }
            for graph in self.graphs.values() {
                watcher.add(graph.folders());
            }
        }

        self.emit(Event::RunStarted {
            files: plan.iter().map(|it| it.file.clone()).collect(),
            complete,
            joins: false,
        });
        if let Some(seed) = self.config.seed {
            // The way to get the same order again.
            self.emit(Event::Log {
                stream: Stream::Stdout,
                text: format!("Random order, with the seed {seed}"),
                file: None,
            });
        }
        self.run = Some(Run {
            started: Instant::now(),
            queue: plan.into(),
            failed: false,
            failures: 0,
            errors: Vec::new(),
            update,
            empty,
            all_files: complete && self.selection.filters.is_empty(),
            reporting: false,
            stop_at: None,
        });
        self.assign()
    }

    /// Compiles what these files load, except what is already known.
    fn load_graphs(&mut self, files: &[Planned]) -> Result<(), String> {
        let kinds: BTreeSet<_> = files
            .iter()
            .map(|it| (it.kind.0, has_dom(&it.kind.1)))
            .collect();
        for (index, dom) in kinds {
            let entries: Vec<_> = files
                .iter()
                .filter(|it| (it.kind.0, has_dom(&it.kind.1)) == (index, dom))
                .flat_map(|it| self.entries(it))
                .collect();
            let project = &self.config.projects[index];
            let graph = match self.graphs.entry((index, dom)) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let path = self.cache.join(format!("vite-{index}-{dom}.json"));
                    let keeps = self
                        .config
                        .fingerprint
                        .clone()
                        .filter(|_| project.keeps_vite);
                    let store = keeps.map(|it| (path, it));
                    entry.insert(Graph::new(Arc::new(project.clone()), dom, store)?)
                }
            };
            graph.load(entries, &mut self.vite)?;
        }
        Ok(())
    }

    fn prepare_packages(&mut self) -> Result<(), String> {
        let mut entries: Vec<_> = self.graphs.values().flat_map(Graph::packages).collect();
        for name in DOM {
            if !self.dom.contains_key(name) && self.known.values().any(|it| it.kind.1 == name) {
                let vitest = self.config.vitest.join("dist/index.js");
                let path = PackageResolver::default().resolve(&vitest, Request::Import, name);
                self.dom.extend(path.map(|path| (name, path)));
            }
        }
        entries.extend(self.dom.values().cloned());
        entries.sort();
        entries.dedup();
        let installed = probe::installed(&self.root);
        let conditions = &self.config.package_conditions;
        let packages = pack::prepare(&self.cache, &installed, conditions, &entries)
            .map_err(|error| format!("a cache folder that cannot be written ({error})"))?;
        if self.packages != packages {
            // Only workers that did not start yet can still take another script.
            if !self.packages.as_os_str().is_empty() {
                self.workers.clear();
            }
            self.packages = packages;
            self.compiled = false;
            self.init_workers();
        }
        Ok(())
    }

    /// How many workers finish these files first. Each one takes time to start, so more of
    /// them can be slower.
    fn limit<'a>(&self, files: impl IntoIterator<Item = (usize, &'a FileId)>) -> usize {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let mut allowed = usize::MAX;
        let times: Vec<_> = files
            .into_iter()
            .map(|(project, file)| {
                let workers = self.config.projects[project].workers();
                allowed = allowed.min(workers.unwrap_or(allowed));
                self.durations.get(&file.path).copied()
            })
            .collect();
        let known: Option<Vec<f64>> = times.iter().copied().collect();
        let useful = match known {
            // Nothing can end before the slowest file.
            Some(known) => {
                let slowest = known.iter().copied().fold(WORKER_START_MS, f64::max);
                (known.iter().sum::<f64>() / slowest).ceil() as usize
            }
            None => cores / 2,
        };
        let limit = useful.min(cores.saturating_sub(1)).min(times.len());
        limit.min(allowed).max(1)
    }

    fn group(&self, planned: &Planned) -> i64 {
        self.config.projects[planned.kind.0].group()
    }

    fn add_worker(&mut self, kind: Kind) -> Result<(), String> {
        let id = self.next_worker;
        self.next_worker += 1;
        let project = &self.config.projects[kind.0];
        let script = worker::scripts(&self.cache, worker::RUNNER)
            .map_err(|error| format!("a cache folder that cannot be written ({error})"))?;
        let worker = Worker::start(
            id,
            kind,
            &self.root,
            &worker::Node {
                env: Some(&self.config.env),
                exec_argv: &project.exec_argv,
                thread: project.threads,
            },
            &script,
            &self.sender,
        )
        .map_err(|error| format!("Node.js did not start ({error})"))?;
        self.workers.push(worker);
        self.init_workers();
        Ok(())
    }

    /// Tells the new workers what they need, once all of it is known.
    fn init_workers(&mut self) {
        let waiting = !self.config.global_setup.is_empty() && self.setup.is_none();
        if self.packages.as_os_str().is_empty() || waiting {
            return;
        }
        let none = Setup::default();
        let setup = self.setup.as_ref().unwrap_or(&none);
        let bail = self.bail();
        for worker in self.workers.iter_mut().filter(|it| !it.told) {
            let project = &self.config.projects[worker.kind.0];
            let provided = setup
                .provided
                .get(project.name.as_deref().unwrap_or(""))
                .unwrap_or(&project.provided);
            worker.send(&Order::Init {
                worker: worker.id,
                root: slashes(&self.root),
                vitest: slashes(&self.config.vitest),
                major: self.config.major(),
                environment: &worker.kind.1,
                environment_package: self.dom.get(worker.kind.1.as_str()).map(String::as_str),
                config: &project.config,
                packages: &self.packages,
                env: &setup.env,
                provided,
                bail,
                tells_uses: self.watcher.is_some() || self.settings.since_last_run,
                silent: self.config.silent,
                coverage: self.coverage.as_ref().map(|it| it.folder.as_path()),
            });
            worker.told = true;
        }
    }

    /// Node and Vitest start next to the tests, because the report needs them right after.
    fn start_reporter(&mut self) -> Result<(), String> {
        let id = self.next_worker;
        let Some(coverage) = &self.coverage else {
            return Ok(());
        };
        self.next_worker += 1;
        probe::create_folder(&coverage.folder)
            .map_err(|error| format!("a cache folder that cannot be written ({error})"))?;
        let reporter = self.start_helper(id, "coverage.mjs")?;
        if let Some(coverage) = &mut self.coverage {
            coverage.reporter = Some(reporter);
        }
        Ok(())
    }

    /// Asks for the report once all tests ran. Returns whether the run has to wait for it.
    fn report_coverage(&mut self, run: &mut Run) -> bool {
        if run.reporting {
            return true;
        }
        if run.stop_at.is_some() {
            return false;
        }
        let Some(Coverage {
            folder,
            reporter: Some(reporter),
            measured,
        }) = &self.coverage
        else {
            return false;
        };
        let filled = self.config.fills_lines;
        let sources: Vec<_> = self
            .graphs
            .iter()
            .map(|(&(project, dom), graph)| {
                let modules: BTreeMap<_, _> = graph
                    .modules()
                    .collect::<Vec<_>>()
                    .into_par_iter()
                    .map(|it| {
                        let map = transform::map_of_own_code(&it.code, &it.map, filled);
                        (&it.id, (&it.code, map))
                    })
                    .collect();
                serde_json::json!({
                    "project": self.config.projects[project].name.as_deref().unwrap_or(""),
                    "environment": if dom { "client" } else { "ssr" },
                    "modules": modules,
                })
            })
            .collect();
        let path = folder.join("sources.json");
        let text = serde_json::to_vec(&sources).expect("text is always valid JSON");
        // Without this file, the reporter explains what is missing.
        let _ = fs::write(&path, text);
        reporter.send(&Order::Report {
            measured,
            sources: &path,
            all_files: run.all_files,
            failed: run.failures > 0,
            file: self.settings.coverage_file.as_deref(),
        });
        run.reporting = true;
        true
    }

    fn reporter_said(&mut self, reply: Reply) {
        let (passed, problem) = match reply {
            Reply::Output { stream, text } => {
                return self.emit(Event::Log {
                    stream,
                    text,
                    file: None,
                });
            }
            Reply::Covered { passed } => (passed, None),
            Reply::Broken { message } => (false, Some(message)),
            Reply::Exited => (false, Some("Its process ended too early.".into())),
            _ => return,
        };
        // The folder stays, because workers can still write to it.
        if let Some(coverage) = &mut self.coverage {
            coverage.reporter = None;
        }
        let Some(mut run) = self.run.take() else {
            return;
        };
        run.failed |= !passed;
        run.errors.extend(problem.map(|message| UnhandledError {
            path: None,
            error: TestError {
                name: "Coverage failed".into(),
                message,
                diff: None,
                stack: vec![],
            },
        }));
        if run.reporting {
            self.finish(run);
        } else {
            self.run = Some(run);
        }
    }

    /// Gives files to free workers, and ends the run when nothing is left.
    fn assign(&mut self) -> Result<(), String> {
        let Some(mut run) = self.run.take() else {
            return Ok(());
        };
        // A group starts when nothing of the one before runs any more.
        let running = self
            .workers
            .iter()
            .filter(|it| it.job.is_some())
            .map(|it| self.config.projects[it.kind.0].group());
        let group = running
            .chain(run.queue.iter().map(|it| self.group(it)))
            .min();
        let now = |it: &&Planned| Some(self.group(it)) == group;
        // The groups are in order, so this one is at the front.
        let count = run.queue.iter().take_while(now).count();
        let later = run.queue.split_off(count);
        let mut current = std::mem::replace(&mut run.queue, later);
        for index in 0..self.workers.len() {
            let worker = &mut self.workers[index];
            if !worker.ready || worker.job.is_some() {
                continue;
            }
            let Some(next) = current.iter().position(|it| it.kind == worker.kind) else {
                continue;
            };
            let Some(planned) = current.remove(next) else {
                continue;
            };
            let graph = &self.graphs[&(planned.kind.0, has_dom(&planned.kind.1))];
            let entries: Vec<_> = self.entries(&planned).collect();
            let worker = &mut self.workers[index];
            let modules = worker.missing(
                graph
                    .reachable(entries)
                    .into_iter()
                    .filter_map(|id| graph.get(id)),
            );
            worker.send(&Order::Run {
                file: &planned.file,
                path: &planned.path,
                modules,
                environment_options: planned.options,
                tags: planned.tags,
                pattern: self.selection.pattern.as_deref(),
                lines: self.selection.lines(&planned.file.path),
                update: run.update,
            });
            worker.job = Some(Job {
                file: planned.file,
                started: Instant::now(),
            });
        }

        let busy = self.workers.iter().filter(|it| it.job.is_some()).count();
        if current.is_empty() && busy == 0 {
            if self.report_coverage(&mut run) {
                self.run = Some(run);
            } else {
                self.finish(run);
            }
            return Ok(());
        }
        // Some file can still wait for a kind of worker that nobody has.
        let limit = self.limit(
            current.iter().map(|it| (it.kind.0, &it.file)).chain(
                self.workers
                    .iter()
                    .filter_map(|it| Some((it.kind.0, &it.job.as_ref()?.file))),
            ),
        );
        let waiting: BTreeSet<_> = current.iter().map(|it| &it.kind).collect();
        for kind in waiting {
            let wanted = current.iter().filter(|it| it.kind == *kind).count();
            let coming = self
                .workers
                .iter()
                .filter(|it| it.kind == *kind && !it.ready)
                .count();
            for _ in coming..wanted {
                if self.workers.len() >= limit {
                    let idle = self
                        .workers
                        .iter()
                        .position(|it| it.ready && it.job.is_none() && it.kind != *kind);
                    let Some(idle) = idle else { break };
                    self.workers.swap_remove(idle);
                }
                self.add_worker(kind.clone())?;
            }
        }
        current.append(&mut run.queue);
        run.queue = current;
        self.run = Some(run);
        Ok(())
    }

    fn finish(&mut self, run: Run) {
        self.keep_seen(&run.errors);
        // Nothing waits for a report any more, and it would show up during the teardown.
        if let Some(coverage) = &mut self.coverage {
            coverage.reporter = None;
        }
        let failed = run.failed
            || (run.empty && !self.config.pass_with_no_tests)
            || (!run.errors.is_empty() && !self.config.ignores_errors());
        self.emit(Event::RunFinished {
            outcome: if run.stop_at.is_some() {
                Outcome::Interrupted
            } else if failed {
                Outcome::Failed
            } else {
                Outcome::Passed
            },
            duration_ms: run.started.elapsed().as_secs_f64() * 1000.0,
            errors: run.errors,
        });
        if let Ok(text) = serde_json::to_vec(&self.durations) {
            let _ = pack::write(&self.cache.join("durations.json"), &text);
        }
        // Code that V8 compiled while it was counting is slower.
        if !self.compiled
            && self.coverage.is_none()
            && !self.workers.iter().any(|it| self.saving == Some(it.id))
            // The one that used the most code leaves the most of it compiled, and a DOM is more than
            // the packages of most tests.
            && let Some(worker) = self
                .workers
                .iter()
                .filter(|it| it.ready)
                .max_by_key(|it| (has_dom(&it.kind.1), it.sent.len()))
        {
            worker.send(&Order::SavePackages);
            self.saving = Some(worker.id);
        }
        let mut idle = 0;
        self.workers.retain(|worker| {
            idle += 1;
            idle <= IDLE_WORKERS || self.saving == Some(worker.id)
        });
    }

    /// The first run leaves the compiled packages for the next ones.
    async fn finish_saving(&mut self, commands: &mut mpsc::UnboundedReceiver<Command>) {
        let end = Instant::now() + Duration::from_secs(5);
        while let Some(saving) = self.saving
            && self.workers.iter().any(|it| it.id == saving)
        {
            tokio::select! {
                biased;
                command = commands.recv() => if command.is_none() { return },
                reply = tokio::time::timeout_at(end.into(), self.replies.recv()) => match reply {
                    Ok(Some((HOST, reply))) => drop(self.host_said(reply)),
                    // Others can end at the same time.
                    Ok(Some((id, Reply::Saved | Reply::Exited | Reply::Broken { .. })))
                        if id == saving => return,
                    Err(_) | Ok(None) => return,
                    Ok(Some(_)) => {}
                },
            }
        }
    }

    /// No test can run. The next run tries the setup again.
    fn setup_failed(&mut self, name: String, message: String) {
        self.host = None;
        self.workers.clear();
        let Some(mut run) = self.run.take() else {
            return;
        };
        run.failed = true;
        run.queue.clear();
        run.errors.push(UnhandledError {
            path: None,
            error: TestError {
                name,
                message,
                diff: None,
                stack: vec![],
            },
        });
        self.finish(run);
    }

    /// Ends the workers, then runs the teardown of `globalSetup` and shows what it says.
    /// It can take as long as it needs, as with Vitest. Returns `false` when milon is gone,
    /// which also ends the wait.
    pub async fn stop_setup(&mut self, commands: &mut mpsc::UnboundedReceiver<Command>) -> bool {
        self.leave_debugger().await;
        self.workers.clear();
        self.setup = None;
        let Some(mut host) = self.host.take() else {
            return true;
        };
        host.stdin = None;
        loop {
            tokio::select! {
                biased;
                command = commands.recv() => match command {
                    Some(command) => self.later.push_back(command),
                    None => return false,
                },
                reply = self.replies.recv() => match reply {
                    Some((HOST, Reply::Output { stream, text })) => {
                        self.emit(Event::Log { stream, text, file: None });
                    }
                    Some((HOST, Reply::HostExited { clean })) => {
                        if !clean {
                            let _ = self.outputs.send(Output::ShutdownFailed);
                        }
                        return true;
                    }
                    _ => {}
                },
            }
        }
    }

    /// A debugger should see that the run is over, and not a lost connection.
    async fn leave_debugger(&mut self) {
        if !self.config.projects.iter().any(|it| it.debugger) {
            return;
        }
        // One that still runs a file can stand at a breakpoint, and would never answer.
        self.workers.retain(|it| it.ready && it.job.is_none());
        for worker in &self.workers {
            worker.send(&Order::Close);
        }
        let end = Instant::now() + CANCEL_GRACE;
        while !self.workers.is_empty() {
            match tokio::time::timeout_at(end.into(), self.replies.recv()).await {
                Ok(Some((HOST, reply))) => drop(self.host_said(reply)),
                Ok(Some((id, Reply::Exited))) => self.workers.retain(|it| it.id != id),
                Ok(Some(_)) => {}
                Err(_) | Ok(None) => return,
            }
        }
    }

    fn host_said(&mut self, reply: Reply) -> Result<(), String> {
        // Late words from a process that was stopped.
        if self.host.is_none() {
            return Ok(());
        }
        match reply {
            Reply::Output { stream, text } => self.emit(Event::Log {
                stream,
                text,
                file: None,
            }),
            Reply::Setup { env, provided } => {
                self.setup = Some(Setup { env, provided });
                self.init_workers();
            }
            Reply::SetupUnfit { what } => return Err(what),
            Reply::SetupFailed { name, message } => self.setup_failed(name, message),
            Reply::HostExited { .. } if self.setup.is_none() => {
                self.emit(Event::Fatal {
                    message: "the globalSetup process ended before it finished".into(),
                });
                self.host = None;
                self.workers.clear();
                self.run = None;
            }
            // Its teardown can no longer run.
            Reply::HostExited { clean } => {
                self.host = None;
                if !clean {
                    let _ = self.outputs.send(Output::ShutdownFailed);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn cancel(&mut self) {
        let Some(run) = &mut self.run else { return };
        run.stop_at
            .get_or_insert_with(|| Instant::now() + CANCEL_GRACE);
        if run.reporting {
            return self.abandon();
        }
        self.stop_early();
    }

    fn bail(&self) -> usize {
        self.settings.bail.unwrap_or(self.config.bail)
    }

    /// Starts no other file, and ends the ones that run as soon as they can.
    fn stop_early(&mut self) {
        let Some(run) = &mut self.run else { return };
        for planned in run.queue.drain(..).collect::<Vec<_>>() {
            self.emit(Event::FileInterrupted { file: planned.file });
        }
        for worker in self.workers.iter().filter(|it| it.job.is_some()) {
            worker.send(&Order::Cancel);
        }
    }

    /// Ends the current run now. A test that never ends cannot stop this.
    fn abandon(&mut self) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        run.stop_at.get_or_insert_with(Instant::now);
        for planned in run.queue.drain(..) {
            self.emit(Event::FileInterrupted { file: planned.file });
        }
        let (busy, idle): (Vec<_>, Vec<_>) =
            self.workers.drain(..).partition(|it| it.job.is_some());
        self.workers = idle;
        for worker in busy {
            if let Some(job) = &worker.job {
                self.emit(Event::FileInterrupted {
                    file: job.file.clone(),
                });
            }
        }
        self.finish(run);
    }

    fn receive(&mut self, id: usize, reply: Reply) -> Result<(), String> {
        if id == HOST {
            return self.host_said(reply);
        }
        if let Some(Coverage {
            reporter: Some(reporter),
            ..
        }) = &self.coverage
            && reporter.id == id
        {
            self.reporter_said(reply);
            return Ok(());
        }
        if self
            .logs
            .borrow()
            .filter
            .as_ref()
            .is_some_and(|it| it.id == id)
        {
            self.filter_said(reply);
            return Ok(());
        }
        // Late words from a worker that was dropped.
        let Some(index) = self.workers.iter().position(|it| it.id == id) else {
            return Ok(());
        };
        let worker = &mut self.workers[index];
        match reply {
            Reply::Ready { compiled } => {
                worker.ready = true;
                self.compiled |= compiled;
                return self.assign();
            }
            Reply::Event {
                event: event @ Event::Log { .. },
            } => return self.emit_log(event),
            Reply::Event { event } => self.report(index, event),
            Reply::Unhandled { error } => {
                if let Some(run) = &mut self.run {
                    run.errors.push(error);
                }
            }
            Reply::Load {
                id,
                importer,
                question,
            } => return self.load(index, &id, importer.as_deref(), question),
            Reply::Failures { question } => {
                let failures = self.run.as_ref().map_or(0, |run| run.failures);
                worker.send(&Order::Failures { question, failures });
            }
            Reply::Bail => self.stop_early(),
            Reply::Measured { measured } => {
                if let Some(coverage) = &mut self.coverage {
                    coverage.measured.push(measured);
                }
            }
            Reply::Cut => {
                if let Some(job) = &worker.job {
                    let file = job.file.clone();
                    self.emit(Event::FileInterrupted { file });
                }
            }
            Reply::Done {
                memory,
                dirty,
                uses,
            } => {
                let kind = (worker.kind.0, has_dom(&worker.kind.1));
                if let Some(job) = worker.job.take()
                    && let Some(uses) = uses
                {
                    self.note_uses(&job.file, kind, uses);
                }
                if dirty || memory > MAX_WORKER_BYTES {
                    self.workers.swap_remove(index);
                }
                return self.assign();
            }
            Reply::Saved => {
                self.saving = None;
                self.compiled = true;
            }
            Reply::Output { stream, text } => {
                let file = worker.job.as_ref().map(|job| job.file.clone());
                self.emit(Event::Log { stream, text, file });
            }
            Reply::Unfit { what } => return Err(what),
            Reply::Broken { message } => return self.lost(index, &message),
            Reply::Exited => {
                return self.lost(
                    index,
                    "The Node.js process ended while this file was running.",
                );
            }
            Reply::Covered { .. }
            | Reply::Shown { .. }
            | Reply::Setup { .. }
            | Reply::SetupFailed { .. }
            | Reply::SetupUnfit { .. }
            | Reply::HostExited { .. } => {}
        }
        Ok(())
    }

    fn lost(&mut self, index: usize, message: &str) -> Result<(), String> {
        let worker = self.workers.swap_remove(index);
        let Some(job) = &worker.job else {
            if !worker.ready {
                // Another one would fail in the same way.
                self.emit(Event::Fatal {
                    message: format!("a test worker could not start: {message}"),
                });
                self.run = None;
            }
            return Ok(());
        };
        let error = TestError {
            name: "Error".into(),
            message: message.into(),
            diff: None,
            stack: vec![],
        };
        let event = Event::FileFinished {
            file: job.file.clone(),
            status: Status::Failed,
            errors: vec![error],
            timings: Timings {
                tests: job.started.elapsed().as_secs_f64() * 1000.0,
                ..Timings::default()
            },
            obsolete: vec![],
        };
        self.note(&event);
        self.emit(event);
        self.assign()
    }

    fn report(&mut self, index: usize, event: Event) {
        let cancelled = self.run.as_ref().is_some_and(|run| run.stop_at.is_some());
        if cancelled && let Event::FileFinished { file, .. } = event {
            self.emit(Event::FileInterrupted { file });
            return;
        }
        if let (Event::FileFinished { file, .. }, Some(job)) = (&event, &self.workers[index].job) {
            self.durations.insert(
                file.path.clone(),
                (job.started.elapsed().as_secs_f64() * 1000.0).round(),
            );
        }
        self.note(&event);
        let failed =
            matches!(&event, Event::TestFinished { test, .. } if test.status == Status::Failed);
        self.emit(event);
        // Two workers can fail at once, and then none of them sees the last failure.
        let bail = self.bail();
        if failed && let Some(run) = &mut self.run {
            run.failures += 1;
            if run.failures == bail {
                self.stop_early();
            }
        }
    }

    /// Keeps what the code of the file does not show.
    fn note_uses(&mut self, file: &FileId, kind: (usize, bool), used: Used) {
        let (Some(planned), Some(graph)) = (self.known.get(file), self.graphs.get(&kind)) else {
            return;
        };
        let known = graph.reachable(self.entries(planned));
        let mut new = used.modules;
        new.retain(|id| !known.contains(id.as_str()));
        let uses = self.uses.entry(file.clone()).or_default();
        uses.modules.extend(new);
        uses.files = used.files;
        uses.unclear = used.unclear;
        // Now, because someone can save one of them while other tests still run.
        if self.seen.is_some() && self.passed.contains_key(file) {
            let outside = self.outside(planned);
            self.passed.insert(file.clone(), Some(outside));
        }
    }

    fn note(&mut self, event: &Event) {
        if let Event::FileFinished { file, status, .. } = event {
            if *status == Status::Failed {
                self.failed.insert(file.clone());
                if let Some(run) = &mut self.run {
                    run.failed = true;
                }
            } else {
                self.failed.remove(file);
                self.passed.insert(file.clone(), None);
            }
        }
    }

    /// Answers a worker that needs a file nobody could see in the code.
    fn load(
        &mut self,
        index: usize,
        id: &str,
        importer: Option<&str>,
        question: u64,
    ) -> Result<(), String> {
        let worker = &mut self.workers[index];
        let root = slashes(&self.config.projects[worker.kind.0].root.join("x.js"));
        let graph = self
            .graphs
            .get_mut(&(worker.kind.0, has_dom(&worker.kind.1)))
            .expect("the worker got files from it");
        let importer = importer.map_or(root.as_str(), |it| it.split('?').next().unwrap_or(it));
        let mut modules: Vec<Arc<Module>> = Vec::new();
        let target = match graph.resolve(importer, id, &mut self.vite) {
            Some(Target::Source(id)) => {
                if let Some(job) = &worker.job {
                    let uses = self.uses.entry(job.file.clone()).or_default();
                    uses.modules.insert(id.clone());
                }
                // Too late to change engines, so the test shows what is missing.
                if let Err(what) = graph.load([id.clone()], &mut self.vite) {
                    modules.push(Arc::new(Module {
                        id: id.clone(),
                        error: Some(format!("milon does not support {what}")),
                        ..Module::default()
                    }));
                } else {
                    modules.extend(
                        graph
                            .reachable([id.clone()])
                            .into_iter()
                            .filter_map(|id| graph.get(id).cloned()),
                    );
                }
                Some(id)
            }
            Some(Target::Package(id)) => Some(id),
            Some(Target::Builtin) => Some(id.to_owned()),
            None => None,
        };
        let modules = worker.missing(modules.iter());
        worker.send(&Order::Answer {
            question,
            modules,
            target,
        });
        Ok(())
    }

    /// Runs everything again with another config.
    async fn reconfigure(
        &mut self,
        config: Config,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), String> {
        self.broken = false;
        // It has the old `onConsoleLog`.
        self.filter_said(Reply::Exited);
        self.matchers = matchers(&config)?;
        self.types = type_matchers(&config)?;
        self.config = config;
        self.vite.restart();
        self.dom.clear();
        self.graphs.clear();
        self.abandon();
        // They point at projects by position, and those can be others now.
        let known = std::mem::take(&mut self.known);
        if !self.stop_setup(commands).await {
            return Ok(());
        }
        let plan = self.plan(&[])?;
        let paths: BTreeSet<_> = plan.iter().map(|it| &it.file.path).collect();
        for file in known.keys().filter(|file| !paths.contains(&file.path)) {
            self.emit(Event::FileRemoved {
                path: file.path.clone(),
            });
        }
        self.start(plan, self.selection.filters.is_empty(), false)
    }

    async fn changed(
        &mut self,
        paths: BTreeSet<PathBuf>,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), String> {
        // A broken config can also be fixed by a file that it could not import.
        if self.broken
            || paths.iter().any(|path| {
                self.config.files.contains(path)
                    || self.config.global_setup.contains(path)
                    || path.file_name().is_some_and(|name| {
                        let name = name.to_string_lossy();
                        name.starts_with(".env")
                            || (name.starts_with("tsconfig") && name.ends_with(".json"))
                    })
            })
        {
            match probe::read(&self.root, &self.cache, &json(&self.settings.options)).await {
                Ok(mut config) => {
                    let left = config.split(&self.settings)?;
                    // The other engine knows only what it started with.
                    let has_types = config.projects.iter().any(|it| it.types.is_some());
                    let left = left.or(has_types.then_some(Left::Types));
                    let same = match (&left, &self.left) {
                        (
                            Some(Left::Projects { projects: new, .. }),
                            Some(Left::Projects { projects: old, .. }),
                        ) => new == old,
                        (new, old) => new == old,
                    };
                    if !same {
                        return Err(match left.or(self.left.take()) {
                            Some(Left::Projects { reason, .. }) => reason,
                            Some(Left::Types) | None => "type tests".into(),
                        });
                    }
                    return self.reconfigure(config, commands).await;
                }
                Err(Failure::Unsupported(reason)) => return Err(reason),
                // Often a file saved halfway. Other files can have changed with it.
                Err(failure @ (Failure::Invalid(_) | Failure::Broken(_))) => {
                    if !self.broken {
                        let reason = match failure {
                            Failure::Invalid(message) => message,
                            Failure::Broken(reason) | Failure::Unsupported(reason) => {
                                format!("of {reason}")
                            }
                        };
                        let reason = reason.lines().next().unwrap_or_default();
                        self.emit(Event::Warning {
                            message: format!("milon keeps the old config, because {reason}"),
                        });
                    }
                    self.broken = true;
                }
            }
        }

        // A new folder can bring files with it, and only the folder is reported.
        let mut paths = paths;
        for folder in paths
            .iter()
            .filter(|path| path.is_dir())
            .cloned()
            .collect::<Vec<_>>()
        {
            if let Some(watcher) = &mut self.watcher {
                watcher.forget(&folder);
            }
            for (index, project) in self.config.projects.iter().enumerate() {
                if let Some(watcher) = &mut self.watcher {
                    watcher.follow(&project.root, &self.matchers[index]);
                }
                paths.extend(self.matchers[index].find_below(&folder));
            }
        }

        let files: FxHashSet<String> = paths.iter().map(|path| slashes(path)).collect();
        let knows = |file: &String| self.graphs.values().any(|graph| graph.knows(file));
        // Each new file counts once. Otherwise a test that writes files would run forever.
        let mut came_or_went = false;
        for path in &paths {
            let file = slashes(path);
            came_or_went |= if !path.exists() {
                knows(&file) | self.unused.remove(&file)
            } else {
                !knows(&file) && self.unused.insert(file)
            };
        }
        self.vite.forget();
        // A test that makes a folder with a `package.json` in it would run forever.
        let old = files.iter().filter(|file| {
            let path = Path::new(file);
            path.is_file() && !path.parent().is_some_and(|it| paths.contains(it))
        });
        let mut run = if self.decides_everything(old)?.is_some() {
            // It can change where an import leads.
            came_or_went = true;
            self.known.keys().cloned().collect()
        } else {
            self.affected(self.known.values(), &files, came_or_went)
        };
        let mut forgotten = Vec::new();
        for graph in self.graphs.values_mut() {
            forgotten.extend(if came_or_went {
                graph.forget_all()
            } else {
                graph.forget(&files)
            });
        }
        for worker in &mut self.workers {
            for id in &forgotten {
                worker.sent.remove(id);
            }
            worker.send(&Order::Forget { ids: &forgotten });
        }

        for path in &paths {
            let shown = relative(&self.root, path);
            for (index, project) in self.config.projects.iter().enumerate() {
                let file = FileId {
                    path: shown.clone(),
                    project: project.name.clone(),
                };
                if !path.is_file() {
                    if self.known.remove(&file).is_some() {
                        run.remove(&file);
                        self.failed.remove(&file);
                        self.uses.remove(&file);
                        self.emit(Event::FileRemoved {
                            path: shown.clone(),
                        });
                    }
                } else if self.matchers[index].has_tests(path) && self.selection.includes(&shown) {
                    // Again even when known, because its environment comment can be new.
                    let planned = Self::planned(index, project, path, shown.clone())?;
                    self.known.insert(file.clone(), planned);
                    run.insert(file);
                }
            }
        }
        if run.is_empty() {
            // The next change is only noticed in files that the graphs know.
            let known: Vec<_> = self.known.values().cloned().collect();
            return self.load_graphs(&known);
        }
        // What was cut short has no result yet, so it runs again too.
        if let Some(current) = &self.run {
            run.extend(current.queue.iter().map(|it| it.file.clone()));
            run.extend(
                self.workers
                    .iter()
                    .filter_map(|it| it.job.as_ref())
                    .map(|it| it.file.clone()),
            );
            self.abandon();
        }
        let plan = run
            .iter()
            .filter_map(|file| self.known.get(file).cloned())
            .collect();
        self.start(plan, false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned(path: &str, project: Option<&str>) -> Planned {
        Planned {
            file: FileId {
                path: path.into(),
                project: project.map(str::to_owned),
            },
            path: path.into(),
            kind: (0, "node".into()),
            options: None,
            tags: vec![],
        }
    }

    fn shard(plan: &[Planned], index: usize, count: usize) -> Vec<FileId> {
        shard_by(&Times::new(), plan, index, count)
    }

    fn shard_by(times: &Times, plan: &[Planned], index: usize, count: usize) -> Vec<FileId> {
        let mut part = plan.to_vec();
        take_shard(&mut part, Shard { index, count }, times);
        part.into_iter().map(|it| it.file).collect()
    }

    /// `docs/invariants.md` proves it for any numbers. This checks that the code says the same.
    #[test]
    fn shards_hold_every_file_once_and_differ_by_one_file() {
        let plan: Vec<_> = (0..40)
            .map(|it| planned(&format!("{it}.ts"), None))
            .collect();
        for files in 0..=plan.len() {
            for count in 1..45 {
                let parts: Vec<_> = (1..=count)
                    .map(|index| shard(&plan[..files], index, count))
                    .collect();
                let sizes = parts.iter().map(Vec::len);
                let (least, most) = (sizes.clone().min().unwrap(), sizes.max().unwrap());
                assert!(most - least <= 1, "{files} files in {count} parts");
                let mut all: Vec<_> = parts.into_iter().flatten().collect();
                assert_eq!(all.len(), files);
                all.sort();
                all.dedup();
                assert_eq!(all.len(), files);
            }
        }
    }

    /// When one part runs in Vitest and another does not, no file may be lost between them.
    #[test]
    fn vitest_takes_the_same_shards() {
        let names = ["a.ts", "src/b.ts", "\u{ff41}.ts", "\u{1f600}.ts", "é.ts"];
        let projects = [
            None,
            Some("a"),
            Some("a b"),
            Some("\u{ff41}"),
            Some("\u{1f600}"),
        ];
        let plan: Vec<_> = names
            .iter()
            .flat_map(|name| projects.map(|project| planned(name, project)))
            .collect();
        // Git can write other line ends on Windows.
        let adapter = include_str!("../../core/src/vitest_adapter.mjs").replace("\r\n", "\n");
        let (_, code) = adapter.split_once("function takeShard").unwrap();
        let (code, _) = code.split_once("\n}\n").unwrap();
        let script = format!(
            "const {{ createHash }} = require('node:crypto')
const toPath = path => path
const times = new Map(JSON.parse(process.argv[2]))
let shard
function takeShard{code}
}}
const files = JSON.parse(process.argv[1]).map(({{ path, project }}) => ({{ moduleId: path, project: {{ name: project ?? '' }} }}))
const all = []
for (let count = 1; count < 8; count++) for (let index = 1; index <= count; index++) {{
  shard = {{ index, count }}
  all.push(takeShard(files).map(({{ moduleId, project }}) => (project.name ? {{ path: moduleId, project: project.name }} : {{ path: moduleId }})))
}}
console.log(JSON.stringify(all))"
        );
        let files: Vec<_> = plan.iter().map(|it| &it.file).collect();
        // Some are new, some take the same time, and one takes none.
        let some: Times = (0..)
            .zip(&files)
            .filter(|(at, _)| at % 3 != 0)
            .map(|(at, file)| (name_of(file), at * at % 11 * 40))
            .collect();
        for times in [Times::new(), some] {
            let listed: Vec<_> = times.iter().collect();
            let output = std::process::Command::new("node")
                .args(["-e", &script])
                .arg(serde_json::to_string(&files).unwrap())
                .arg(serde_json::to_string(&listed).unwrap())
                .output()
                .unwrap();
            let theirs: Vec<Vec<FileId>> = serde_json::from_slice(&output.stdout).unwrap();
            let ours: Vec<_> = (1..8)
                .flat_map(|count| (1..=count).map(move |index| (index, count)))
                .map(|(index, count)| shard_by(&times, &plan, index, count))
                .collect();
            assert_eq!(ours, theirs);
        }
    }

    proptest::proptest! {
        /// The longest part is never more than one file longer than the shortest.
        #[test]
        fn parts_by_time_hold_every_file_once(
            known in proptest::collection::vec(proptest::option::of(0..5000u64), 1..60),
            count in 1..12usize,
        ) {
            let name = |at: usize| format!("{at}.ts");
            let plan: Vec<_> = (0..known.len()).map(|at| planned(&name(at), None)).collect();
            let times: Times = known.iter().enumerate().filter_map(|(at, time)| Some((name(at), (*time)?))).collect();
            let parts: Vec<_> = (1..=count).map(|index| shard_by(&times, &plan, index, count)).collect();
            let mut all: Vec<_> = parts.iter().flatten().cloned().collect();
            proptest::prop_assert_eq!(all.len(), plan.len());
            all.sort();
            all.dedup();
            proptest::prop_assert_eq!(all.len(), plan.len());
            if times.len() == plan.len() {
                let long = |part: &Vec<FileId>| part.iter().map(|it| times[&it.path].max(1)).sum::<u64>();
                let (least, most) = (parts.iter().map(long).min().unwrap(), parts.iter().map(long).max().unwrap());
                proptest::prop_assert!(most - least <= *times.values().max().unwrap().max(&1));
            }
        }

        #[test]
        fn a_mixed_order_holds_every_file_once(files in 0..200usize, seed in 0u32..u32::MAX) {
            let mut plan: Vec<_> = (0..files).map(|it| planned(&format!("{it:03}"), None)).collect();
            shuffle(&mut plan, f64::from(seed));
            let mut names: Vec<_> = plan.into_iter().map(|it| it.path).collect();
            names.sort();
            proptest::prop_assert_eq!(names, (0..files).map(|it| format!("{it:03}")).collect::<Vec<_>>());
        }
    }
}
