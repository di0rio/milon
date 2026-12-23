//! Reads the project's config through Node and remembers the answer.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{BuildHasher, Hasher},
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
};

use regex::Regex;
use rustc_hash::FxBuildHasher;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

use crate::{config::Config, pack::write};

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Unsupported { unsupported: String },
    Broken { broken: String },
    Config(Box<Config>),
}

const PROBE: &str = concat!(include_str!("reports.mjs"), include_str!("probe.mjs"));

/// Why there is no config to work with.
pub enum Failure {
    /// The project needs Vitest itself.
    Unsupported(String),
    /// The config does not load.
    Broken(String),
}

#[derive(Serialize, Deserialize)]
struct Cached {
    fingerprint: String,
    /// Checked too, because the config can import them.
    files: Vec<PathBuf>,
    config: Config,
}

pub fn cache_folder(root: &Path) -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            let home = std::env::home_dir()?;
            Some(if cfg!(target_os = "macos") {
                home.join("Library/Caches")
            } else if cfg!(windows) {
                home.join("AppData/Local")
            } else {
                home.join(".cache")
            })
        })
        .unwrap_or_else(std::env::temp_dir);
    let mut hasher = FxBuildHasher.build_hasher();
    hasher.write(root.as_os_str().as_encoded_bytes());
    // The workers run a lot of code from here. Below a folder with this name, Vitest does not
    // measure its coverage and `worker.mjs` leaves it out of stack traces.
    base.join("milon/node_modules")
        .join(format!("{:016x}", hasher.finish()))
}

/// What a config file looks at besides other files that it imports.
#[derive(Debug, PartialEq)]
enum Reads {
    Variables(Vec<String>),
    /// It takes variables without a fixed name.
    AnyVariable,
    /// Files, dates and the like, so only running it tells the answer.
    Anything,
}

impl Reads {
    fn of(text: &str) -> Self {
        static ANYTHING: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"['"](?:node:)?(?:fs|fs/promises|child_process|os|http|https)['"]|\bglob(?:Sync)?\b|fast-glob|tinyglobby|fetch\(|Date\b|Math\.random|readFile"#).unwrap()
        });
        static ENV: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"\benv\b(?:\??\.([A-Za-z_]\w*)|\[['"](\w+)['"]\]|(\s*:))?"#).unwrap()
        });
        if ANYTHING.is_match(text) {
            return Self::Anything;
        }
        let mut names = Vec::new();
        for found in ENV.captures_iter(text) {
            match found.get(1).or_else(|| found.get(2)) {
                Some(name) => names.push(name.as_str().to_owned()),
                // `env: {}` is an option of Vitest.
                None if found.get(3).is_some() => {}
                None => return Self::AnyVariable,
            }
        }
        if text.contains("loadEnv") {
            Self::AnyVariable
        } else {
            Self::Variables(names)
        }
    }
}

/// Everything that can change what the config says.
fn fingerprint(root: &Path, files: &[PathBuf], projects: &[PathBuf]) -> String {
    const NAMES: [&str; 9] = [
        "vitest.config.ts",
        "vitest.config.mts",
        "vitest.config.js",
        "vitest.config.mjs",
        "vite.config.ts",
        "vite.config.mts",
        "vite.config.js",
        "vite.config.mjs",
        "package.json",
    ];
    const LOCKS: [&str; 9] = [
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
        "tsconfig.json",
        // Written by each install, which can come long after a new lockfile.
        "node_modules/.package-lock.json",
        "node_modules/.modules.yaml",
        "node_modules/.yarn-state.yml",
    ];
    let mut parts = BTreeMap::new();
    let mut add = |path: PathBuf| {
        if let Ok(data) = fs::metadata(&path) {
            let time = data
                .modified()
                .ok()
                .and_then(|it| it.duration_since(std::time::UNIX_EPOCH).ok());
            parts.insert(
                path.to_string_lossy().into_owned(),
                format!("{} {:?}", data.len(), time),
            );
        }
    };
    for folder in projects.iter().map(PathBuf::as_path).chain([root]) {
        NAMES.iter().for_each(|name| add(folder.join(name)));
    }
    files.iter().cloned().for_each(&mut add);
    for folder in root.ancestors() {
        LOCKS.iter().for_each(|name| add(folder.join(name)));
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".env") {
                add(entry.path());
            }
        }
    }

    // Not every package manager leaves such a file, and the config is only good for the
    // Vitest that wrote it.
    let vitest = root.ancestors().find_map(|folder| {
        fs::read_to_string(folder.join("node_modules/vitest/package.json")).ok()
    });
    parts.insert("vitest".into(), vitest.unwrap_or_default());

    let mut names = BTreeSet::from(
        [
            "CI",
            "NODE_ENV",
            "GITHUB_ACTIONS",
            "NODE_OPTIONS",
            "NO_COLOR",
            "FORCE_COLOR",
        ]
        .map(str::to_owned),
    );
    names.extend(
        std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| name.starts_with("VITE")),
    );
    for file in files {
        match Reads::of(&fs::read_to_string(file).unwrap_or_default()) {
            Reads::Variables(found) => names.extend(found),
            Reads::AnyVariable => names.extend(
                std::env::vars_os()
                    .filter_map(|(name, _)| name.into_string().ok())
                    .filter(|name| !matches!(name.as_str(), "_" | "SHLVL" | "OLDPWD")),
            ),
            Reads::Anything => {}
        }
    }
    for name in names {
        let value = std::env::var_os(&name).unwrap_or_default();
        parts.insert(format!("${name}"), value.to_string_lossy().into_owned());
    }
    let mut hasher = FxBuildHasher.build_hasher();
    hasher.write(format!("{} {parts:?}", env!("CARGO_PKG_VERSION")).as_bytes());
    hasher.write(PROBE.as_bytes());
    format!("{:016x}", hasher.finish())
}

fn roots(config: &Config) -> Vec<PathBuf> {
    config.projects.iter().map(|it| it.root.clone()).collect()
}

pub async fn read(root: &Path, cache: &Path) -> Result<Config, Failure> {
    let path = cache.join("config.json");
    if let Some(cached) = fs::read(&path)
        .ok()
        .and_then(|text| serde_json::from_slice::<Cached>(&text).ok())
        && cached.fingerprint == fingerprint(root, &cached.files, &roots(&cached.config))
    {
        return Ok(cached.config);
    }

    let mut node = Command::new("node")
        .args(["--input-type=module", "--eval", PROBE])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| Failure::Unsupported(format!("Node.js did not start ({error})")))?;
    let mut output = BufReader::new(node.stdout.take().expect("stdout is piped"));
    let mut line = Vec::new();
    // Only until the answer: Node 24 sometimes hangs while it exits, after Vite's native
    // code was loaded.
    let answer = loop {
        line.clear();
        if !matches!(output.read_until(b'\n', &mut line).await, Ok(1..)) {
            return Err(Failure::Broken("a config that stopped Node.js".into()));
        }
        if let Some(answer) = line.strip_prefix(b"\x1e") {
            break answer;
        }
    };
    // The full answer has `unsupported: null`, which does not match the first variant.
    match serde_json::from_slice(answer) {
        Ok(Answer::Unsupported { unsupported }) => Err(Failure::Unsupported(unsupported)),
        Ok(Answer::Broken { broken }) => Err(Failure::Broken(broken)),
        Ok(Answer::Config(config)) => {
            let files = config.files.clone();
            let certain = files.iter().all(|file| {
                Reads::of(&fs::read_to_string(file).unwrap_or_default()) != Reads::Anything
            });
            if !config.cacheable || !certain {
                let _ = fs::remove_file(&path);
                let _ = fs::create_dir_all(cache);
                return Ok(*config);
            }
            let cached = Cached {
                fingerprint: fingerprint(root, &files, &roots(&config)),
                files,
                config: *config,
            };
            let saved = fs::create_dir_all(cache).and_then(|()| {
                write(
                    &path,
                    &serde_json::to_vec(&cached).expect("config is valid JSON"),
                )
            });
            // A read-only home only costs time.
            drop(saved);
            Ok(cached.config)
        }
        Err(error) => Err(Failure::Unsupported(format!(
            "a config that milon could not read ({error})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_vitest_needs_another_answer() {
        let root = std::env::temp_dir().join(format!("milon-upgrade-{}", std::process::id()));
        let vitest = root.join("node_modules/vitest");
        fs::create_dir_all(&vitest).unwrap();
        let fingerprint_of = |version: &str| {
            fs::write(vitest.join("package.json"), version).unwrap();
            fingerprint(&root, &[], &[])
        };
        let (old, new, again) = (
            fingerprint_of("5.1.2"),
            fingerprint_of("5.1.3"),
            fingerprint_of("5.1.2"),
        );
        fs::remove_dir_all(&root).unwrap();
        assert_ne!(old, new);
        assert_eq!(old, again);
    }

    #[test]
    fn finds_what_a_config_reads() {
        let names = |text| Reads::of(text);
        assert_eq!(
            names("export default { test: { env: { A: process.env.B, c: process.env['D'] } } }"),
            Reads::Variables(vec!["B".into(), "D".into()])
        );
        assert_eq!(names("const { FLAG } = process.env"), Reads::AnyVariable);
        assert_eq!(names("process.env[name]"), Reads::AnyVariable);
        assert_eq!(
            names("import { readdirSync } from 'node:fs'"),
            Reads::Anything
        );
        assert_eq!(names("test: { globals: true }"), Reads::Variables(vec![]));
    }
}
