//! Reads the project's config through Node and remembers the answer.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{BuildHasher, Hasher},
    io,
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

use crate::{
    config::Config,
    pack::{self, write},
    resolve::PackageResolver,
    transform::Request,
    worker,
};

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Unsupported { unsupported: String },
    Invalid { invalid: String },
    Broken { broken: String },
    Config(Box<Config>),
}

/// Why there is no config to work with.
pub enum Failure {
    /// The project needs Vitest itself.
    Unsupported(String),
    /// Vitest cannot load the config either. Holds what it said.
    Invalid(String),
    /// The config does not load here.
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
        // Not the temporary folder: other users can write there, and milon runs code from here.
        .unwrap_or_else(|| root.join("node_modules/.cache"));
    let mut hasher = FxBuildHasher.build_hasher();
    hasher.write(root.as_os_str().as_encoded_bytes());
    // The workers run a lot of code from here. Below a folder with this name, Vitest does not
    // measure its coverage and `worker.mjs` leaves it out of stack traces.
    base.join("milon/node_modules")
        .join(format!("{:016x}", hasher.finish()))
}

/// Makes a folder of the cache. The config in it can hold secrets, so on Unix only the owner
/// can open the `milon` folder, which closes everything below it.
pub fn create_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        let milon = folder
            .ancestors()
            .find(|it| it.file_name().is_some_and(|name| name == "milon"));
        // What is above belongs to others too, so it gets the usual mode.
        if let Some(above) = milon.and_then(Path::parent) {
            fs::create_dir_all(above)?;
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        // Older versions left it open. Code that another user can change must not run, but root
        // may use the cache of someone else, as containers do. A failure in a folder of one's own
        // is no danger: the disk can be read-only, or know no modes.
        if let Some(milon) = milon
            && let Err(error) = fs::set_permissions(milon, fs::Permissions::from_mode(0o700))
            && fs::metadata(milon)?.uid() != nix::unistd::geteuid().as_raw()
        {
            return Err(io::Error::new(
                error.kind(),
                format!("{} belongs to another user", milon.display()),
            ));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    fs::create_dir_all(folder)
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
            Regex::new(r#"['"](?:node:)?(?:fs|fs/promises|child_process|os|http|https)['"]|\bglob(?:Sync)?\b|fast-glob|tinyglobby|fetch\(|Date\b|Math\.random|readFile|dotenv[\s\S]*\bpath\b|createRequire|loadEnv\s+as\b"#).unwrap()
        });
        static ENV: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"\benv\b(?:\??\.([A-Za-z_]\w*)|\[['"](\w+)['"]\]|(\s*:\s*\{))?"#).unwrap()
        });
        // Only the `.env` files of the known folders are watched.
        static LOAD_ENV: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"loadEnv\(\s*[^,()]+,\s*process\.cwd\(\)\s*[,)]").unwrap()
        });
        // `const { env: { NAME } } = process`
        static PROCESS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[=(,]\s*process\s*(?:[^\s.?\[]|$)").unwrap());
        if ANYTHING.is_match(text)
            || text.matches("loadEnv(").count() != LOAD_ENV.find_iter(text).count()
        {
            return Self::Anything;
        }
        if PROCESS.is_match(text) {
            return Self::AnyVariable;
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
        if text.contains("loadEnv") || text.contains("dotenv") {
            Self::AnyVariable
        } else {
            Self::Variables(names)
        }
    }
}

/// Whether a CI runs milon. Not all of them set `CI`. The same names are in `config.mjs`.
fn in_ci(variable: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    const CLOUDS: [&str; 4] = [
        "TF_BUILD",
        "TEAMCITY_VERSION",
        "JENKINS_URL",
        "CODEBUILD_BUILD_ARN",
    ];
    variable("CI").is_some()
        || CLOUDS
            .iter()
            .any(|name| variable(name).is_some_and(|value| !value.is_empty()))
}

/// Variables that many packages read, whatever the config says.
const COMMON: [&str; 7] = [
    "CI",
    "VITEST",
    "NODE_ENV",
    "GITHUB_ACTIONS",
    "NODE_OPTIONS",
    "NO_COLOR",
    "FORCE_COLOR",
];

/// Whether a config uses a package of the same workspace. Its files can change like the config,
/// and Vite does not name them.
fn imports_own_package(file: &Path, text: &str) -> bool {
    static IMPORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\b(?:from|import|require)\s*\(?\s*['"]([^'"./][^'"]*)['"]"#).unwrap()
    });
    let resolver = PackageResolver::default();
    IMPORT.captures_iter(text).any(|found| {
        [Request::Import, Request::Require]
            .into_iter()
            .filter_map(|request| resolver.resolve(file, request, &found[1]))
            .any(|path| !path.contains("/node_modules/"))
    })
}

/// Names what the package manager installed, by the content of its files.
pub fn installed(root: &Path) -> String {
    const LOCKS: [&str; 8] = [
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
        // Written by each install, which can come long after a new lockfile.
        "node_modules/.package-lock.json",
        "node_modules/.pnpm/lock.yaml",
        "node_modules/.yarn-state.yml",
    ];
    // Of pnpm too, for a store in another place. Only this one has the time of the install.
    let pnpm = |folder: &Path| {
        let text = fs::read_to_string(folder.join("node_modules/.modules.yaml")).ok()?;
        let lines = text.lines().filter(|line| !line.contains("prunedAt"));
        Some(lines.collect::<String>())
    };
    let mut hasher = FxBuildHasher.build_hasher();
    for folder in root.ancestors() {
        let found = LOCKS.map(|name| pack::content(&folder.join(name)).ok());
        hasher.write(format!("{found:?} {:?}", pnpm(folder)).as_bytes());
    }
    format!("{:016x}", hasher.finish())
}

/// The program behind `node`. With `bunx --bun` it is Bun, and Node.js cannot read the config that
/// Bun wrote. The real path, because version managers make a new link for each terminal.
fn node() -> Option<PathBuf> {
    let name = if cfg!(windows) { "node.exe" } else { "node" };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .find_map(|folder| fs::canonicalize(folder.join(name)).ok())
}

/// Everything that can change what the config says.
fn fingerprint(
    root: &Path,
    files: &[PathBuf],
    folders: &[PathBuf],
    prefixes: &[String],
    options: &str,
) -> String {
    const CONFIGS: [&str; 12] = [
        "vitest.config.ts",
        "vitest.config.mts",
        "vitest.config.cts",
        "vitest.config.js",
        "vitest.config.mjs",
        "vitest.config.cjs",
        "vite.config.ts",
        "vite.config.mts",
        "vite.config.cts",
        "vite.config.js",
        "vite.config.mjs",
        "vite.config.cjs",
    ];
    const NAMES: [&str; 5] = [
        "svelte.config.js",
        "svelte.config.mjs",
        "svelte.config.ts",
        "svelte.config.mts",
        "package.json",
    ];
    let mut parts = BTreeMap::new();
    let mut add = |path: PathBuf| {
        // Not its date, which is new after each checkout and install of a CI.
        if let Ok(hash) = pack::content(&path) {
            parts.insert(path.to_string_lossy().into_owned(), hash.to_string());
        }
    };
    for folder in folders.iter().map(PathBuf::as_path).chain([root]) {
        let names = CONFIGS.iter().chain(&NAMES);
        names.for_each(|name| add(folder.join(name)));
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(".env") {
                add(entry.path());
            }
        }
    }
    files.iter().cloned().for_each(&mut add);
    for folder in root.ancestors() {
        add(folder.join("tsconfig.json"));
        // Vitest 4 also looks for the config in the folders above.
        CONFIGS.iter().for_each(|name| add(folder.join(name)));
    }

    // Not every package manager leaves such a file, and the config is only good for the
    // Vitest that wrote it.
    let vitest = root.ancestors().find_map(|folder| {
        fs::read_to_string(folder.join("node_modules/vitest/package.json")).ok()
    });
    parts.insert("vitest".into(), vitest.unwrap_or_default());
    parts.insert("installed".into(), installed(root));
    parts.insert("node".into(), format!("{:?}", node()));

    let mut names = BTreeSet::from(COMMON.map(str::to_owned));
    names.extend(
        std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| {
                name.starts_with("VITE") || prefixes.iter().any(|it| name.starts_with(it))
            }),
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
    for name in ["config.mjs", "probe.mjs", "vite.mjs"] {
        hasher.write(worker::code_of(name).as_bytes());
    }
    hasher.write(options.as_bytes());
    format!("{:016x}", hasher.finish())
}

/// Where each project has its files, and its `.env` files.
fn folders(config: &Config) -> Vec<PathBuf> {
    let projects = config.projects.iter();
    let mut folders: Vec<_> = projects
        .flat_map(|it| it.env_dirs.iter().chain([&it.root]).cloned())
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

fn prefixes(config: &Config) -> Vec<String> {
    let projects = config.projects.iter();
    projects.flat_map(|it| it.env_prefixes.clone()).collect()
}

/// `options` win over the config, as JSON.
pub async fn read(root: &Path, cache: &Path, options: &str) -> Result<Config, Failure> {
    let unusable = |error: io::Error| {
        Failure::Unsupported(format!("a cache folder that cannot be used ({error})"))
    };
    // Also when the config comes from the cache, to close what an older milon left open.
    create_folder(cache).map_err(unusable)?;
    let path = cache.join("config.json");
    // A config can hold secrets, from variables that a package reads for it too, and a CI can
    // keep the cache where others can read it.
    let public = in_ci(|name| std::env::var_os(name));
    if public {
        // Before anything can fail, because an older milon can have left them. What Vite
        // compiled can hold values too.
        for entry in fs::read_dir(cache).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if name == "config.json" || name.to_string_lossy().starts_with("vite-") {
                let _ = fs::remove_file(entry.path());
            }
        }
    } else if let Some(cached) = fs::read(&path)
        .ok()
        .and_then(|text| serde_json::from_slice::<Cached>(&text).ok())
        && cached.fingerprint
            == fingerprint(
                root,
                &cached.files,
                &folders(&cached.config),
                &prefixes(&cached.config),
                options,
            )
    {
        return Ok(Config {
            fingerprint: Some(cached.fingerprint),
            ..cached.config
        });
    }

    let script = worker::helper(cache, "probe.mjs").map_err(unusable)?;
    let mut node = Command::new("node")
        .arg(script)
        .arg(options)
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
        Ok(Answer::Invalid { invalid }) => Err(Failure::Invalid(invalid)),
        Ok(Answer::Broken { broken }) => Err(Failure::Broken(broken)),
        Ok(Answer::Config(config)) => {
            let files = config.files.clone();
            let certain = files.iter().all(|file| {
                let text = fs::read_to_string(file).unwrap_or_default();
                Reads::of(&text) != Reads::Anything && !imports_own_package(file, &text)
            });
            if public || !config.cacheable || !certain {
                let _ = fs::remove_file(&path);
                return Ok(*config);
            }
            let cached = Cached {
                fingerprint: fingerprint(
                    root,
                    &files,
                    &folders(&config),
                    &prefixes(&config),
                    options,
                ),
                files,
                config: *config,
            };
            let saved = create_folder(cache).and_then(|()| {
                write(
                    &path,
                    &serde_json::to_vec(&cached).expect("config is valid JSON"),
                )
            });
            // A read-only home only costs time.
            drop(saved);
            Ok(Config {
                fingerprint: Some(cached.fingerprint),
                ..cached.config
            })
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
            fingerprint(&root, &[], &[], &[], "{}")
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
    fn a_checkout_with_new_dates_needs_no_other_answer() {
        let root = std::env::temp_dir().join(format!("milon-checkout-{}", std::process::id()));
        let modules = root.join("node_modules");
        fs::create_dir_all(&modules).unwrap();
        let fingerprint_at = |seconds: u64, lock: &str| {
            for (path, text) in [
                (
                    root.join("vitest.config.ts"),
                    "export default {}".to_owned(),
                ),
                (root.join("pnpm-lock.yaml"), lock.to_owned()),
                (
                    modules.join(".modules.yaml"),
                    format!("store: v1\nprunedAt: {seconds}\n"),
                ),
            ] {
                fs::write(&path, text).unwrap();
                let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
                let file = fs::File::options().append(true).open(path).unwrap();
                file.set_modified(time).unwrap();
            }
            fingerprint(&root, &[], &[], &[], "{}")
        };
        let (old, again, new) = (
            fingerprint_at(1000, "a"),
            fingerprint_at(2000, "a"),
            fingerprint_at(2000, "b"),
        );
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(old, again);
        assert_ne!(again, new);
    }

    #[test]
    fn finds_what_a_config_reads() {
        let names = |text| Reads::of(text);
        assert_eq!(
            names("export default { test: { env: { A: process.env.B, c: process.env['D'] } } }"),
            Reads::Variables(vec!["B".into(), "D".into()])
        );
        assert_eq!(names("const { FLAG } = process.env"), Reads::AnyVariable);
        for text in [
            "process.env[name]",
            "const { env: vars } = process",
            "const { env: { FLAG } } = process\nexport default {}",
            "loadEnv(mode, process.cwd(), '')",
        ] {
            assert_eq!(names(text), Reads::AnyVariable, "{text}");
        }
        assert_eq!(names("import 'dotenv/config'"), Reads::AnyVariable);
        // Nothing notices a change of these files.
        for text in [
            "dotenv.config({ path: '../.env' })",
            "loadEnv(mode, '../..')",
            "loadEnv(mode, './env', '')",
            "loadEnv(mode, process.cwd()); loadEnv(mode, folder)",
            "createRequire(import.meta.url)('./settings.json')",
        ] {
            assert_eq!(names(text), Reads::Anything, "{text}");
        }
        assert_eq!(
            names("import { readdirSync } from 'node:fs'"),
            Reads::Anything
        );
        assert_eq!(names("test: { globals: true }"), Reads::Variables(vec![]));
    }

    #[cfg(unix)]
    #[test]
    fn a_package_of_the_workspace_is_not_an_installed_one() {
        let root = std::env::temp_dir().join(format!("milon-workspace-{}", std::process::id()));
        let modules = root.join("node_modules");
        for (folder, package) in [
            (root.join("packages/own"), r#"{ "main": "index.js" }"#),
            (
                root.join("packages/old"),
                r#"{ "exports": { "require": "./index.js" } }"#,
            ),
            (modules.join("installed"), r#"{ "main": "index.js" }"#),
        ] {
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("package.json"), package).unwrap();
            fs::write(folder.join("index.js"), "").unwrap();
        }
        for name in ["own", "old"] {
            let to = root.join("packages").join(name);
            std::os::unix::fs::symlink(to, modules.join(name)).unwrap();
        }
        let config = root.join("vitest.config.js");
        let own = |text: &str| imports_own_package(&config, text);
        let found = [
            own("import preset from 'own'"),
            own("const preset = require('old')"),
            own("import x from 'installed'; import y from './local'; import z from 'missing'"),
        ];
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [true, true, false]);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_open_the_cache() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("milon-mode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let milon = base.join("milon");
        let folder = milon.join("node_modules/hash");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        create_folder(&folder).unwrap();
        assert_eq!((mode(&milon), mode(&folder)), (0o700, 0o700));
        // As an older version left it.
        fs::set_permissions(&milon, fs::Permissions::from_mode(0o755)).unwrap();
        create_folder(&folder).unwrap();
        assert_eq!(mode(&milon), 0o700);
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_cache_of_another_user_is_refused() {
        let base = std::env::temp_dir().join(format!("milon-owner-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        // Root could close the folder of the system, so this must not run as root.
        if !nix::unistd::geteuid().is_root() {
            let milon = base.join("milon");
            std::os::unix::fs::symlink("/usr", &milon).unwrap();
            let error = create_folder(&milon).unwrap_err().to_string();
            assert!(error.ends_with("belongs to another user"), "{error}");
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_ci_without_the_usual_variable_is_known() {
        let with = |set: &'static str, value: &'static str| {
            in_ci(move |name| (name == set).then(|| value.into()))
        };
        assert!(with("CI", "false") && with("TF_BUILD", "True") && with("JENKINS_URL", "x"));
        assert!(!with("TF_BUILD", "") && !with("HOME", "x"));
    }
}
