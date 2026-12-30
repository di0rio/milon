//! What the engine needs from the project's Vitest config, as printed by `probe.mjs`.

use std::{collections::BTreeMap, path::PathBuf};

use milon_protocol::{Reports, Settings};
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub version: String,
    /// Functions of the config choose the tests of a changed file.
    pub watch_patterns: bool,
    /// Variables that the config changed. `None` where it removed one.
    pub env: BTreeMap<String, Option<String>>,
    /// Conditions for imports between packages, besides the ones of Node.js.
    pub package_conditions: Vec<String>,
    /// The answer depends only on what the fingerprint covers.
    pub cacheable: bool,
    /// Changes with everything that decides how plugins compile. `None` where nothing they
    /// compiled may be kept.
    #[serde(default)]
    pub fingerprint: Option<String>,
    pub coverage: bool,
    /// Why only Vitest can measure the coverage of this project.
    pub coverage_blocker: Option<String>,
    /// Whether the source maps of the project's Vite have a position for every line.
    pub fills_lines: bool,
    pub reports: Reports,
    /// The folder of the installed `vitest` package.
    pub vitest: PathBuf,
    /// The config file and everything it imports.
    pub files: Vec<PathBuf>,
    /// The `globalSetup` files of the root and of every project.
    pub global_setup: Vec<PathBuf>,
    pub pass_with_no_tests: bool,
    /// Files that affect every test, as globs. Without the ones that Vitest adds by itself.
    pub rerun_triggers: Vec<String>,
    /// How many failed tests end a run, or 0.
    pub bail: usize,
    /// Which logs of the tests are shown.
    pub silent: Silent,
    /// `onConsoleLog` decides about each log, and only Node can call it.
    pub filters_logs: bool,
    /// Of the random order of files or tests, when the config asks for one.
    pub seed: Option<f64>,
    /// The seed also mixes the files, and not only the tests in them.
    pub shuffles_files: bool,
    pub projects: Vec<Project>,
}

/// What needs Vitest itself, while milon runs the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Left {
    Projects {
        projects: Vec<String>,
        reason: String,
    },
    /// The type tests of every project.
    Types,
}

/// Which files hold type tests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Types {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Silent {
    No,
    Yes,
    /// Shows only the logs of tests that failed.
    PassedOnly,
}

impl Config {
    /// Takes out the projects that only Vitest can run. `Err` says why it has to run all.
    pub fn split(&mut self, settings: &Settings) -> Result<Option<Left>, String> {
        const TYPES: &str = "type tests";
        // Vitest prepares a `globalSetup` for the type tests too, and it must run once.
        let types_too = !self.global_setup.is_empty();
        let blocked = |project: &Project| project.blocker.clone();
        let Some(reason) = self.projects.iter().find_map(blocked).or_else(|| {
            let has_types = self.projects.iter().any(|it| it.types.is_some());
            (types_too && has_types).then(|| TYPES.into())
        }) else {
            return Ok(None);
        };
        // There is a single Vitest next to milon, and it runs whole projects now.
        for project in &mut self.projects {
            if project.types.take().is_some() {
                project.blocker.get_or_insert_with(|| TYPES.into());
            }
        }
        // Neither engine waits for the other, and each of them uses all the cores.
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let group = self.projects[0].group();
        let waits = self.projects.iter().any(|it| {
            it.group() != group
                || it
                    .workers()
                    .is_some_and(|it| it < cores.saturating_sub(1).max(2))
        });
        // Two engines cannot share a setup, count together or mix the files of each other.
        let shares = waits
            || self.seed.is_some()
            || !self.global_setup.is_empty()
            || self.coverage
            || settings.coverage
            || settings.shard.is_some()
            || settings.bail.unwrap_or(self.bail) > 0;
        let (left, mine): (Vec<_>, Vec<_>) = std::mem::take(&mut self.projects)
            .into_iter()
            .partition(|it| it.blocker.is_some());
        // Vitest starts projects by name, and reads some characters as a pattern.
        let names: Option<Vec<_>> = left
            .into_iter()
            .map(|it| it.name.filter(|name| !name.contains(['*', '!'])))
            .collect();
        match names {
            Some(projects) if !shares && !mine.is_empty() => {
                self.projects = mine;
                Ok(Some(Left::Projects { projects, reason }))
            }
            _ => Err(reason),
        }
    }

    /// Errors outside the tests do not fail the run.
    pub fn ignores_errors(&self) -> bool {
        self.projects.iter().any(|it| it.ignore_unhandled)
    }

    pub fn major(&self) -> u32 {
        self.version
            .split('.')
            .next()
            .and_then(|major| major.parse().ok())
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub name: Option<String>,
    /// Why only Vitest can run it.
    pub blocker: Option<String>,
    /// Present when it has type tests, which only Vitest can run.
    pub types: Option<Types>,
    pub root: PathBuf,
    pub dir: PathBuf,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// Files that hold tests when they mention `import.meta.vitest`.
    pub include_source: Vec<String>,
    pub environment: String,
    pub setup_files: Vec<PathBuf>,
    pub max_workers: Option<usize>,
    pub file_parallelism: bool,
    /// Projects with a lower number run first.
    pub group_order: i64,
    /// Tests run in a thread of the worker, where some of Node.js behaves differently.
    pub threads: bool,
    pub debugger: bool,
    pub inline: Vec<Pattern>,
    pub inline_all: bool,
    /// Files that Node.js loads, although they would be compiled otherwise.
    pub external: Vec<Pattern>,
    pub alias: Vec<Alias>,
    /// An expression for the files that the plugins of the project compile. Rust does the rest.
    pub vite: Option<String>,
    /// What they compile depends only on files that milon can see.
    pub keeps_vite: bool,
    /// Vitest 4 also hoists mocks out of functions and blocks.
    pub nested_mocks: bool,
    pub ssr: ResolveOptions,
    pub client: ResolveOptions,
    pub jsx: Jsx,
    /// Stylesheets are compiled instead of ignored.
    pub css: bool,
    /// CSS modules give the class name as written, without a hash.
    pub plain_class_names: bool,
    pub tsconfig_paths: bool,
    /// Its files have an address without the name of the folder.
    pub public_dir: Option<PathBuf>,
    /// Images smaller than this become part of the code.
    pub assets_inline_limit: usize,
    pub ignore_unhandled: bool,
    /// Vitest's own config for its workers. Only Node can read it.
    pub config: String,
    /// `test.provide`, serialized like `config`.
    pub provided: String,
    /// Flags for the worker's `node`.
    pub exec_argv: Vec<String>,
    /// Where the `.env` files are.
    pub env_dirs: Vec<PathBuf>,
    /// How the variables start that tests see in `import.meta.env`.
    pub env_prefixes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Jsx {
    pub runtime: Option<String>,
    /// The runtime when neither the config nor `tsconfig.json` names one.
    pub default_runtime: String,
    pub import_source: Option<String>,
    pub pragma: Option<String>,
    pub pragma_frag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveOptions {
    pub conditions: Vec<String>,
    #[serde(rename = "mainFields")]
    pub main_fields: Vec<String>,
    pub extensions: Vec<String>,
    #[serde(rename = "preserveSymlinks")]
    pub preserve_symlinks: bool,
    pub dedupe: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alias {
    pub find: Pattern,
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Pattern {
    Regex { source: String, flags: String },
    Text { text: String },
}

impl Project {
    /// Files of one group run at the same time, and a group waits for the one before. As in
    /// Vitest, projects that want a single worker come last when they name no order.
    pub fn group(&self) -> i64 {
        if self.group_order == 0 && self.workers() == Some(1) {
            i64::MAX
        } else {
            self.group_order
        }
    }

    pub fn workers(&self) -> Option<usize> {
        if self.file_parallelism {
            self.max_workers
        } else {
            Some(1)
        }
    }
}

impl Pattern {
    /// `Err` holds the source of an expression that Rust cannot run, such as a lookahead.
    pub fn regex(&self) -> Result<Option<Regex>, String> {
        let Self::Regex { source, flags } = self else {
            return Ok(None);
        };
        let flags = if flags.contains('i') { "(?i)" } else { "" };
        // JavaScript allows an escaped slash, Rust does not need it.
        Regex::new(&format!("{flags}{}", source.replace("\\/", "/")))
            .map(Some)
            .map_err(|_| source.clone())
    }
}
