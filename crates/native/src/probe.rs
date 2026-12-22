//! Reads the project's config through Node and remembers the answer.

use std::{
    collections::BTreeMap,
    fs,
    hash::{BuildHasher, Hasher},
    path::{Path, PathBuf},
    process::Stdio,
};

use regex::Regex;
use rustc_hash::FxBuildHasher;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::{config::Config, pack::write};

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Unsupported { unsupported: String },
    Config(Box<Config>),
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
    base.join("milon").join(format!("{:016x}", hasher.finish()))
}

/// Everything that can change what the config says.
fn fingerprint(root: &Path, files: &[PathBuf]) -> String {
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
    const LOCKS: [&str; 6] = [
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
        "tsconfig.json",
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
    NAMES.iter().for_each(|name| add(root.join(name)));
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

    // The config reads some variables by name. Comparing all of them would never match.
    let used = Regex::new(r#"env(?:\.|\[['"])([A-Za-z_][A-Za-z0-9_]*)"#).unwrap();
    let mut names = vec![
        "CI".to_owned(),
        "NODE_ENV".into(),
        "GITHUB_ACTIONS".into(),
        "NODE_OPTIONS".into(),
        "NO_COLOR".into(),
        "FORCE_COLOR".into(),
    ];
    names.extend(
        std::env::vars()
            .map(|(name, _)| name)
            .filter(|name| name.starts_with("VITE")),
    );
    for file in files {
        if let Ok(text) = fs::read_to_string(file) {
            names.extend(used.captures_iter(&text).map(|found| found[1].to_owned()));
        }
    }
    for name in names {
        let value = std::env::var(&name).unwrap_or_default();
        parts.insert(format!("${name}"), value);
    }
    let mut hasher = FxBuildHasher.build_hasher();
    hasher.write(format!("{} {parts:?}", env!("CARGO_PKG_VERSION")).as_bytes());
    hasher.write(include_bytes!("probe.mjs"));
    format!("{:016x}", hasher.finish())
}

/// `Err` says why the project needs Vitest itself.
pub async fn read(root: &Path, cache: &Path) -> Result<Config, String> {
    let path = cache.join("config.json");
    if let Some(cached) = fs::read(&path)
        .ok()
        .and_then(|text| serde_json::from_slice::<Cached>(&text).ok())
        && cached.fingerprint == fingerprint(root, &cached.files)
    {
        return Ok(cached.config);
    }

    let output = Command::new("node")
        .args(["--input-type=module", "--eval", include_str!("probe.mjs")])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| format!("Node.js did not start ({error})"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let answer = text
        .lines()
        .find_map(|line| line.strip_prefix('\u{1e}'))
        .ok_or("a config that stopped Node.js")?;
    // The full answer has `unsupported: null`, which does not match the first variant.
    match serde_json::from_str(answer) {
        Ok(Answer::Unsupported { unsupported }) => Err(unsupported),
        Ok(Answer::Config(config)) => {
            let files = config.files.clone();
            let cached = Cached {
                fingerprint: fingerprint(root, &files),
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
        Err(error) => Err(format!("a config that milon could not read ({error})")),
    }
}
