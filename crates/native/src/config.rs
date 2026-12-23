//! What the engine needs from the project's Vitest config, as printed by `probe.mjs`.

use std::path::PathBuf;

use milon_protocol::Reports;
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub version: String,
    /// The answer depends only on what the fingerprint covers.
    pub cacheable: bool,
    /// It has values of variables, which can be secrets.
    pub loads_env: bool,
    pub coverage: bool,
    /// Why only Vitest can measure the coverage of this project.
    pub coverage_blocker: Option<String>,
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
    pub projects: Vec<Project>,
}

impl Config {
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
    pub root: PathBuf,
    pub dir: PathBuf,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub environment: String,
    pub setup_files: Vec<PathBuf>,
    pub max_workers: Option<usize>,
    pub file_parallelism: bool,
    pub inline: Vec<Pattern>,
    pub inline_all: bool,
    pub alias: Vec<Alias>,
    pub ssr: ResolveOptions,
    pub client: ResolveOptions,
    pub jsx: Jsx,
    /// Stylesheets are compiled instead of ignored.
    pub css: bool,
    /// CSS modules give the class name as written, without a hash.
    pub plain_class_names: bool,
    pub tsconfig_paths: bool,
    /// Images smaller than this become part of the code.
    pub assets_inline_limit: usize,
    pub ignore_unhandled: bool,
    /// Vitest's own config for its workers. Only Node can read it.
    pub config: String,
    /// `test.provide`, serialized like `config`.
    pub provided: String,
    /// Flags for the worker's `node`.
    pub exec_argv: Vec<String>,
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
