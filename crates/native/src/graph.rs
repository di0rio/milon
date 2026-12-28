//! Every file a test can load, already compiled.

use std::{
    collections::BTreeMap,
    hash::Hasher,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use rayon::{iter::Either, prelude::*};
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::{
    config::Project,
    expand,
    glob::slashes,
    mocks,
    resolve::{PUBLIC, PackageResolver, SourceResolver, Target, Tsconfigs, is_builtin},
    transform::{self, Package, Request},
    vite::{Compiled, Vite},
};

/// The worker has its own of these. The same list is in `worker.mjs` and `config.mjs`.
const OWN: [&str; 5] = [
    "vitest",
    "vitest/suite",
    "vitest/environments",
    "@vitest/runner",
    "@vitest/spy",
];

/// One file of the project, as a worker needs it.
#[derive(Debug, Default, Serialize)]
pub struct Module {
    pub id: String,
    pub code: String,
    pub map: String,
    /// What the file asks for at run time, for example in `vi.importActual`, by its text.
    pub resolved: BTreeMap<String, String>,
    /// Why the file cannot run, shown when a test imports it.
    pub error: Option<String>,
    /// The line and column of `error`.
    pub error_at: Option<(u32, u32)>,
    /// What kind of error, when it is no `SyntaxError`.
    pub error_name: Option<String>,
    #[serde(skip)]
    pub sources: Vec<String>,
    #[serde(skip)]
    pub packages: Vec<String>,
    /// Some import was not found, so a new file can fix it.
    #[serde(skip)]
    pub incomplete: bool,
    /// Files that a plugin may have read to compile this one.
    #[serde(skip)]
    pub reads: Vec<String>,
}

impl Module {
    /// Whether one of `files` decides what this module is.
    pub fn depends_on(&self, files: &FxHashSet<&str>) -> bool {
        let file = self.id.split('?').next().unwrap_or(&self.id);
        files.contains(file)
            || files.contains(self.id.as_str())
            || self.reads.iter().any(|file| files.contains(file.as_str()))
    }
}

/// Helpers without a file, which stay the same until the lockfile changes.
fn same_everywhere(id: &str) -> bool {
    [
        "\0plugin-vue:",
        "\0/plugin-vue",
        "\0vite/",
        "\0@oxc-project+runtime",
    ]
    .iter()
    .any(|it| id.starts_with(it))
}

/// See [`Graph::reads`].
#[derive(Default)]
struct Reads {
    /// Of all the files. `None` when something else can decide too.
    hash: Option<u64>,
    /// The files besides the one that Vite compiles.
    files: Vec<String>,
    /// It lists files with `import.meta.glob`.
    globs: bool,
}

/// What Vite compiled earlier, by id.
/// The line and column of a name in quotes.
fn place_of(text: &str, name: &str) -> Option<(u32, u32)> {
    let places = text.lines().zip(1..);
    let quoted = ['"', '\'', '`'].map(|quote| format!("{quote}{name}{quote}"));
    places
        .filter_map(|(line, number)| {
            let at = quoted.iter().find_map(|it| line.find(it))?;
            let column = line[..at].encode_utf16().count() + 1;
            Some((number, u32::try_from(column).ok()?))
        })
        .next()
}

#[derive(Serialize, Deserialize)]
struct Kept {
    /// Of the config that compiled them.
    fingerprint: String,
    modules: BTreeMap<String, (u64, Compiled)>,
}

pub struct Graph {
    project: Arc<Project>,
    resolver: SourceResolver,
    tsconfigs: Tsconfigs,
    modules: FxHashMap<String, Arc<Module>>,
    environment: &'static str,
    /// The files that Vite compiles in any case.
    vite: Option<Regex>,
    kept: Kept,
    /// Where `kept` goes, when it may be kept.
    store: Option<PathBuf>,
}

const ASSETS: [&str; 39] = [
    "apng",
    "bmp",
    "png",
    "jpg",
    "jpeg",
    "jfif",
    "pjpeg",
    "pjp",
    "gif",
    "ico",
    "webp",
    "avif",
    "cur",
    "jxl",
    "mp4",
    "webm",
    "ogg",
    "mp3",
    "wav",
    "flac",
    "aac",
    "opus",
    "mov",
    "m4a",
    "vtt",
    "woff",
    "woff2",
    "eot",
    "ttf",
    "otf",
    "webmanifest",
    "pdf",
    "txt",
    "glb",
    "gltf",
    "hdr",
    "obj",
    "heic",
    "heif",
];

/// Vite changes these addresses for a browser.
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\bnew\s+URL\s*\(\s*(?:'[^']+'|"[^"]+"|`[^`]+`)\s*,\s*import\.meta\.url"#).unwrap()
});

const STYLES: [&str; 9] = [
    "css", "scss", "sass", "less", "styl", "stylus", "pcss", "postcss", "sss",
];
const SCRIPTS: [&str; 8] = ["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"];

/// Suffixes that make Vite load something other than the file's own code.
fn special(query: &str) -> bool {
    query.split('&').any(|part| {
        let name = part.split('=').next().unwrap_or(part);
        matches!(
            name,
            "worker" | "sharedworker" | "init" | "wasm" | "raw" | "url"
        )
    })
}

impl Graph {
    /// `store` is the file for what Vite compiles, and the fingerprint of the config.
    pub fn new(
        project: Arc<Project>,
        dom: bool,
        store: Option<(PathBuf, String)>,
    ) -> Result<Self, String> {
        let (store, fingerprint) = store.unzip();
        let fingerprint = fingerprint.unwrap_or_default();
        let kept = store
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|text| serde_json::from_slice(&text).ok())
            .filter(|kept: &Kept| kept.fingerprint == fingerprint)
            .unwrap_or_else(|| Kept {
                fingerprint,
                modules: BTreeMap::new(),
            });
        Ok(Self {
            environment: if dom { "client" } else { "ssr" },
            vite: project
                .vite
                .as_deref()
                .map(|files| Regex::new(files).map_err(|error| error.to_string()))
                .transpose()?,
            kept,
            store,
            resolver: SourceResolver::new(&project, dom)
                .map_err(|pattern| format!("the pattern {pattern} in the config"))?,
            tsconfigs: Tsconfigs::default(),
            modules: FxHashMap::default(),
            project,
        })
    }

    /// Compiles whatever these files need and is not known yet. `Err` says what this
    /// engine cannot do.
    pub fn load(
        &mut self,
        entries: impl IntoIterator<Item = String>,
        vite: &mut Vite,
    ) -> Result<(), String> {
        let mut added = false;
        let mut seen: FxHashSet<String> = FxHashSet::default();
        let mut level: Vec<String> = entries
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .collect();
        while !level.is_empty() {
            let missing: Vec<_> = level
                .iter()
                .filter(|id| !self.modules.contains_key(*id))
                .collect();
            let (loaded, foreign): (Vec<_>, Vec<_>) =
                missing
                    .into_par_iter()
                    .partition_map(|id| match self.compile(id) {
                        Some(module) => Either::Left(module),
                        None => Either::Right(id.clone()),
                    });
            let foreign = self.compile_with(vite, &foreign, &mut added)?;
            for module in loaded.into_iter().chain(foreign) {
                self.modules.insert(module.id.clone(), Arc::new(module));
            }
            level = level
                .iter()
                .flat_map(|id| &self.modules[id].sources)
                .filter(|id| seen.insert((*id).clone()))
                .cloned()
                .collect();
        }
        if added && let Some(store) = &self.store {
            self.kept.modules.retain(|id, _| {
                same_everywhere(id)
                    || id
                        .split('?')
                        .next()
                        .is_some_and(|it| Path::new(it).exists())
            });
            let text = serde_json::to_vec(&self.kept).expect("text is always valid JSON");
            // A read-only home only costs time.
            let _ = crate::pack::write(store, &text);
        }
        Ok(())
    }

    /// Takes these files from the cache, or lets Vite compile them.
    fn compile_with(
        &mut self,
        vite: &mut Vite,
        ids: &[String],
        added: &mut bool,
    ) -> Result<Vec<Module>, String> {
        let mut reads: FxHashMap<&str, Reads> = ids
            .par_iter()
            .map(|id| (id.as_str(), self.reads(id)))
            .collect();
        let mut found = Vec::new();
        let mut missing = Vec::new();
        for id in ids {
            let now = reads.get(id.as_str()).and_then(|it| it.hash);
            match self.kept.modules.get(id) {
                Some((hash, compiled)) if Some(*hash) == now => found.push(compiled.clone()),
                _ => missing.push(id.as_str()),
            }
        }
        if !missing.is_empty() {
            let name = self.project.name.as_deref().unwrap_or("");
            for mut compiled in vite.compile(name, self.environment, &missing)? {
                self.hoist(&mut compiled);
                if self.store.is_some()
                    && compiled.error.is_none()
                    && let Some(hash) = reads.get(compiled.id.as_str()).and_then(|it| it.hash)
                {
                    let entry = (hash, compiled.clone());
                    self.kept.modules.insert(compiled.id.clone(), entry);
                    *added = true;
                }
                found.push(compiled);
            }
        }
        let modules = found.into_iter().map(|compiled| {
            let reads = reads.remove(compiled.id.as_str());
            self.adopt(compiled, reads.unwrap_or_default())
        });
        Ok(modules.collect())
    }

    fn mock_rules<'b>(&'b self, id: &'b str) -> mocks::Rules<'b> {
        let root = slashes(&self.project.root);
        mocks::Rules {
            file: id
                .strip_prefix(&root)
                .map_or(id, |it| it.trim_start_matches('/')),
            nested: self.project.nested_mocks,
        }
    }

    /// Vite leaves the mocks where they are.
    fn hoist(&self, compiled: &mut Compiled) {
        let rules = self.mock_rules(&compiled.id);
        let (message, name, at) = match mocks::hoist_compiled(&compiled.code, &compiled.map, &rules)
        {
            Ok(None) => return,
            Ok(Some((code, map))) => {
                (compiled.code, compiled.map) = (code, map);
                return;
            }
            Err(transform::Error::Syntax {
                message,
                line,
                column,
            }) => (message, "SyntaxError", (line, column)),
            Err(transform::Error::Misplaced {
                message,
                line,
                column,
            }) => (message, "Error", (line, column)),
            Err(transform::Error::Unsupported) => return,
        };
        compiled.error = Some(message);
        compiled.error_name = Some(name.into());
        compiled.error_at = Some(at);
    }

    fn adopt(&self, compiled: Compiled, reads: Reads) -> Module {
        let mut module = Module {
            // So that a new or deleted file compiles it again while watching.
            incomplete: compiled.error.is_some() || reads.globs,
            id: compiled.id,
            code: compiled.code,
            map: compiled.map,
            error: compiled.error,
            error_at: compiled.error_at,
            error_name: compiled.error_name,
            reads: reads.files,
            ..Module::default()
        };
        for (text, id) in compiled.resolved {
            let id = slashes(Path::new(&id));
            // Node.js loads these, see `link`.
            if OWN.contains(&id.as_str())
                || id.contains("/node_modules/vitest/")
                || id.contains("/node_modules/@vitest/")
            {
                module.resolved.insert(text, id);
                continue;
            }
            match self.resolver.target(id.clone()) {
                Target::Source(id) => module.sources.push(id),
                Target::Package(id) => module.packages.push(id),
                Target::Builtin => {}
            }
            module.resolved.insert(text, id);
        }
        module
    }

    /// What decides the code of a file that Vite compiles. A component can take its types from
    /// other files, which are gone from the result.
    fn reads(&self, id: &str) -> Reads {
        // These name files in ways that only the preprocessor or Vite can follow.
        static HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"import\.meta\.(?:glob|env)|\bprocess\.env|@(?:import|use|forward|config|plugin|reference)\b|<(?:style|template)[^>]*\blang\s*="#).unwrap()
        });
        static TEXT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"\b(?:from|import|src|require)\s*[(=]?\s*['"]([^'"\n]+)['"]"#).unwrap()
        });
        if same_everywhere(id) {
            return Reads {
                hash: Some(0),
                ..Reads::default()
            };
        }
        let file = id.split('?').next().unwrap_or(id);
        let extension = file.rsplit('.').next().unwrap_or("");
        let mut hidden = STYLES.contains(&extension);
        let mut globs = false;
        let mut seen = FxHashSet::from_iter([file.to_owned()]);
        let mut files = vec![file.to_owned()];
        let mut hasher = rustc_hash::FxHasher::default();
        let mut next = 0;
        while let Some(file) = files.get(next).cloned() {
            next += 1;
            let text = match std::fs::read(&file) {
                Ok(text) => text,
                // Without a file, only the plugin knows what decides the code.
                Err(_) if next == 1 => return Reads::default(),
                Err(_) => continue,
            };
            let text = String::from_utf8_lossy(&text);
            hidden |= HIDDEN.is_match(&text);
            globs |= next == 1 && expand::can_glob(&text);
            hasher.write(file.as_bytes());
            hasher.write(text.as_bytes());
            for found in TEXT.captures_iter(&text) {
                if let Some(Target::Source(id)) = self.resolver.resolve(Path::new(&file), &found[1])
                    && let Some(file) = id.split('?').next()
                    && seen.insert(file.to_owned())
                {
                    files.push(file.to_owned());
                }
            }
        }
        files.remove(0);
        Reads {
            hash: (!hidden).then(|| hasher.finish()),
            files,
            globs,
        }
    }

    pub fn get(&self, id: &str) -> Option<&Arc<Module>> {
        self.modules.get(id)
    }

    pub fn modules(&self) -> impl Iterator<Item = &Module> {
        self.modules.values().map(Arc::as_ref)
    }

    /// The files that `entries` load, themselves included.
    pub fn reachable(&self, entries: impl IntoIterator<Item = String>) -> FxHashSet<&str> {
        let mut seen = FxHashSet::default();
        let mut stack: Vec<_> = entries
            .into_iter()
            .filter_map(|id| self.modules.get(&id))
            .collect();
        while let Some(module) = stack.pop() {
            if seen.insert(module.id.as_str()) {
                stack.extend(module.sources.iter().filter_map(|id| self.modules.get(id)));
            }
        }
        seen
    }

    pub fn packages(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .modules
            .values()
            .flat_map(|module| module.packages.iter().cloned())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Whether the file is part of the project's code, as far as anyone knows.
    pub fn knows(&self, file: &str) -> bool {
        self.modules
            .keys()
            .any(|id| id.split('?').next() == Some(file))
    }

    /// Files with an import that was not found.
    pub fn incomplete(&self) -> impl Iterator<Item = &str> {
        self.modules
            .values()
            .filter(|module| module.incomplete)
            .map(|module| module.id.as_str())
    }

    /// Folders with code, which can be outside the project.
    pub fn folders(&self) -> FxHashSet<PathBuf> {
        self.modules
            .keys()
            // Plugins make up names for files that do not exist.
            .filter(|id| Path::new(id).is_absolute())
            .filter_map(|id| Some(Path::new(id.split('?').next()?).parent()?.to_owned()))
            .collect()
    }

    /// Returns the forgotten ids.
    pub fn forget(&mut self, files: &FxHashSet<String>) -> Vec<String> {
        let files = files.iter().map(String::as_str).collect();
        let ids: Vec<_> = self
            .modules
            .values()
            .filter(|module| module.depends_on(&files))
            .map(|module| module.id.clone())
            .collect();
        for id in &ids {
            self.modules.remove(id);
        }
        ids
    }

    /// Files came or went, so every import can now lead somewhere else.
    pub fn forget_all(&mut self) -> Vec<String> {
        self.resolver.clear();
        self.modules.drain().map(|(id, _)| id).collect()
    }

    pub fn resolve(&self, importer: &str, specifier: &str, vite: &mut Vite) -> Option<Target> {
        let everything = self.vite.as_ref().is_some_and(|it| it.as_str().is_empty());
        let found = if everything {
            None
        } else {
            self.resolver.resolve(Path::new(importer), specifier)
        };
        if found.is_some() || self.vite.is_none() {
            return found;
        }
        let name = self.project.name.as_deref().unwrap_or("");
        let id = vite.resolve(name, self.environment, importer, specifier)?;
        Some(self.resolver.target(slashes(Path::new(&id))))
    }

    /// `None` when only Vite can do it.
    fn compile(&self, id: &str) -> Option<Module> {
        // Plugins make up names that are no paths.
        let made_up = id.contains('\0') || !Path::new(id).is_absolute();
        if made_up || self.vite.as_ref().is_some_and(|files| files.is_match(id)) {
            return None;
        }
        let (file, query) = id.split_once('?').unwrap_or((id, ""));
        let path = Path::new(file);
        let extension = path
            .extension()
            .and_then(|it| it.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let value = |code: String| Module {
            id: id.to_owned(),
            code: default_export(&code),
            ..Module::default()
        };
        let read = || {
            crate::read_code(path).map_err(|error| {
                Box::new(Module {
                    id: id.to_owned(),
                    error: Some(format!("Cannot read {file}: {error}")),
                    incomplete: true,
                    ..Module::default()
                })
            })
        };
        let text = match query {
            "raw" if !STYLES.contains(&extension.as_str()) => match read() {
                Ok(text) => return Some(value(quote(&text))),
                Err(failed) => return Some(*failed),
            },
            "url" if extension != "svg" && !STYLES.contains(&extension.as_str()) => {
                return Some(value(quote(&self.url(file, query))));
            }
            // Vitest empties stylesheets it does not compile, whatever the suffix.
            _ if STYLES.contains(&extension.as_str()) => {
                if self.project.css {
                    return None;
                }
                return Some(value(self.style(id, &extension)));
            }
            // Any other suffix makes a second copy of a script, as in Vite.
            _ if SCRIPTS.contains(&extension.as_str()) && !special(query) => match read() {
                Ok(text) => text,
                Err(failed) => return Some(*failed),
            },
            "" | "url" | PUBLIC => match extension.as_str() {
                "svg" => match crate::read_code(path) {
                    Ok(text) if text.len() < self.project.assets_inline_limit => {
                        return Some(value(inline_svg(&text)));
                    }
                    _ => return Some(value(quote(&self.url(file, query)))),
                },
                kind if ASSETS.contains(&kind) => {
                    return Some(value(quote(&self.url(file, query))));
                }
                "json" => match read() {
                    Ok(text) => {
                        return Some(Module {
                            id: id.to_owned(),
                            code: json(&text),
                            ..Module::default()
                        });
                    }
                    Err(failed) => return Some(*failed),
                },
                kind if SCRIPTS.contains(&kind) => match read() {
                    Ok(text) => text,
                    Err(failed) => return Some(*failed),
                },
                _ => return None,
            },
            _ => return None,
        };

        if self.environment == "client" && ADDRESS.is_match(&text) {
            return None;
        }
        let mut module = Module {
            id: id.to_owned(),
            ..Module::default()
        };
        let tsconfig = self.tsconfigs.of(path);
        let root = slashes(&self.project.root);
        let files = expand::Files {
            root: &root,
            id,
            alias: &|specifier| self.resolver.alias(specifier),
            tsconfig_paths: self.project.tsconfig_paths,
        };
        // For a DOM, Vite refuses a file with an import that leads nowhere, also when it never
        // runs. With plugins, only Vite knows all names.
        let refuses = self.environment == "client" && self.vite.is_none();
        let mut missing = None;
        let result = transform::source(
            path,
            &text,
            &self.project.jsx,
            tsconfig.as_ref().map(|it| &it.compiler_options),
            &files,
            &self.mock_rules(id),
            |specifier| {
                let before = std::mem::take(&mut module.incomplete);
                let to = self.link(&mut module, path, specifier);
                let is_address = specifier.starts_with("data:") || specifier.contains("//");
                if refuses && module.incomplete && !is_address && !self.is_optional(path, specifier)
                {
                    missing.get_or_insert_with(|| specifier.to_owned());
                }
                module.incomplete |= before;
                to
            },
        );
        match result {
            Ok(_) if let Some(name) = missing => {
                let shown = crate::glob::relative(&self.project.root, path);
                module.error = Some(format!(
                    "Failed to resolve import \"{name}\" from \"{shown}\". Does the file exist?"
                ));
                module.error_name = Some("Error".into());
                module.error_at = place_of(&text, &name);
            }
            Ok(source) => {
                for path_text in source.mocks {
                    if let Some(to) = self.link(&mut module, path, &path_text) {
                        module.resolved.insert(path_text, to);
                    }
                }
                // So that a new or deleted file compiles it again while watching.
                module.incomplete |= source.globbed;
                module.code = source.code;
                module.map = source.map;
            }
            Err(transform::Error::Syntax {
                message,
                line,
                column,
            }) => {
                module.error = Some(message);
                module.error_at = Some((line, column));
            }
            Err(transform::Error::Misplaced {
                message,
                line,
                column,
            }) => {
                module.error = Some(message);
                module.error_name = Some("Error".into());
                module.error_at = Some((line, column));
            }
            Err(transform::Error::Unsupported) => return None,
        }
        Some(module)
    }

    /// Vite lets a package leave out what its `package.json` calls an optional peer, except in
    /// files right in the root.
    fn is_optional(&self, importer: &Path, specifier: &str) -> bool {
        let mut parts = specifier.split('/');
        let name = match (parts.next(), parts.next()) {
            (Some(scope), Some(name)) if scope.starts_with('@') => format!("{scope}/{name}"),
            (name, _) => name.unwrap_or_default().to_owned(),
        };
        let folder = importer.parent().unwrap_or(importer);
        if folder == self.project.root {
            return false;
        }
        let package = folder.ancestors().find_map(|folder| {
            let text = std::fs::read(folder.join("package.json")).ok()?;
            let package: serde_json::Value = serde_json::from_slice(&text).ok()?;
            package["name"].is_string().then_some(package)
        });
        package.is_some_and(|it| {
            it["peerDependencies"][&name].is_string()
                && it["peerDependenciesMeta"][&name]["optional"] == true
        })
    }

    fn link(&self, module: &mut Module, path: &Path, specifier: &str) -> Option<String> {
        if OWN.contains(&specifier) {
            return Some(specifier.to_owned());
        }
        // Node.js loads the others, as `vitest/config`.
        if specifier.starts_with("vitest/") || specifier.starts_with("@vitest/") {
            return match self.resolver.resolve(path, specifier)? {
                Target::Source(id) | Target::Package(id) => Some(id),
                Target::Builtin => None,
            };
        }
        match self.resolver.resolve(path, specifier) {
            Some(Target::Source(id)) => {
                module.sources.push(id.clone());
                Some(id)
            }
            Some(Target::Package(id)) => {
                module.packages.push(id.clone());
                Some(id)
            }
            Some(Target::Builtin) => None,
            None => {
                module.incomplete = true;
                None
            }
        }
    }

    /// What Vitest exports for a stylesheet it does not compile.
    fn style(&self, id: &str, extension: &str) -> String {
        let (file, query) = id.split_once('?').unwrap_or((id, ""));
        let module = file[..file.len() - extension.len()].ends_with(".module.");
        if !module || query.split('&').any(|it| it == "inline") {
            return "\"\"".into();
        }
        if self.project.plain_class_names {
            return "new Proxy(Object.create(null), { get(_, style) { return style } })".into();
        }
        let path = crate::glob::relative(&self.project.root, Path::new(id));
        // Once and early, because tests can replace `createHash`.
        format!(
            "(hash => new Proxy(Object.create(null), {{ get(_, style) {{ return `_${{style}}_${{hash}}` }} }}))(process.getBuiltinModule('crypto').createHash('sha1').update({}).digest('hex').slice(0, 6))",
            quote(&path)
        )
    }

    /// Where Vite's server would serve a file.
    fn url(&self, file: &str, query: &str) -> String {
        let public = self.project.public_dir.as_deref().map(slashes);
        if let Some(public) = public.filter(|_| query == PUBLIC) {
            return file.strip_prefix(&public).unwrap_or(file).to_owned();
        }
        match file.strip_prefix(&slashes(&self.project.root)) {
            Some(rest) if rest.starts_with('/') => rest.to_owned(),
            _ => format!("/@fs/{}", file.trim_start_matches('/')),
        }
    }
}

/// Whether the code gets the address of the file, or a small image itself.
pub fn is_asset(file: &str) -> bool {
    let kind = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    kind == "svg" || ASSETS.contains(&kind.as_str())
}

/// Vite puts small images of this kind in the code, also while developing.
fn inline_svg(text: &str) -> String {
    static NESTED_QUOTES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""[^"']*'[^"]*"|'[^'"]*"[^']*'"#).unwrap());
    static BETWEEN_TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r">\s+<").unwrap());
    static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
    if text.contains("<text") || text.contains("<foreignObject") || NESTED_QUOTES.is_match(text) {
        return format!(
            "'data:image/svg+xml;base64,' + Buffer.from({}).toString('base64')",
            quote(text)
        );
    }
    let text = BETWEEN_TAGS.replace_all(text.trim(), "><");
    let text = [
        ('"', "'"),
        ('%', "%25"),
        ('#', "%23"),
        ('<', "%3c"),
        ('>', "%3e"),
    ]
    .iter()
    .fold(text.into_owned(), |text, (from, to)| {
        text.replace(*from, to)
    });
    quote(&format!(
        "data:image/svg+xml,{}",
        SPACE.replace_all(&text, "%20")
    ))
}

fn quote(text: &str) -> String {
    serde_json::to_string(text).expect("text is always valid JSON")
}

fn default_export(value: &str) -> String {
    format!("__vite_ssr_exportName__(\"default\", () => __value);\nconst __value = {value};\n")
}

fn json(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}');
    format!(
        "{}if (__value && typeof __value === 'object' && !Array.isArray(__value)) for (const key of Object.keys(__value)) if (key !== 'default') __vite_ssr_exportName__(key, () => __value[key]);\n",
        default_export(&format!("JSON.parse({})", quote(text)))
    )
}

/// One file of a package.
pub struct PackageModule {
    pub id: String,
    pub code: Package,
    pub requests: Vec<(Request, String, String)>,
    /// What was not found, often an optional package.
    pub missing: Vec<(Request, String)>,
}

/// Compiles the packages that `entries` load. Broken files stay out, and Node reports them
/// if a test really needs them.
pub fn packages(resolver: &PackageResolver, entries: &[String]) -> Vec<PackageModule> {
    let mut seen: FxHashSet<String> = entries.iter().cloned().collect();
    let mut level = entries.to_vec();
    let mut all = Vec::new();
    while !level.is_empty() {
        let loaded: Vec<_> = level
            .par_iter()
            .filter_map(|id| package(resolver, id))
            .collect();
        level = loaded
            .iter()
            .flat_map(|module| module.requests.iter().map(|(_, _, to)| to))
            .filter(|id| seen.insert((*id).clone()))
            .cloned()
            .collect();
        all.extend(loaded);
    }
    all.sort_by(|a, b| a.id.cmp(&b.id));
    all
}

/// The test runtime itself must exist only once.
fn is_vitest(id: &str) -> bool {
    id.contains("/node_modules/vitest/") || id.contains("/node_modules/@vitest/")
}

fn package(resolver: &PackageResolver, id: &str) -> Option<PackageModule> {
    let path = PathBuf::from(id);
    let extension = path.extension()?.to_str()?;
    let mut found = Vec::new();
    let code = match extension {
        _ if is_vitest(id) => Package::Native,
        "json" => {
            let text = crate::read_code(&path).ok()?;
            Package::Cjs(format!("module.exports = JSON.parse({})", quote(&text)))
        }
        "js" | "mjs" | "cjs" => {
            let text = crate::read_code(&path).ok()?;
            transform::package(&text, resolver.is_module(&path), &mut found)
        }
        _ => Package::Native,
    };
    let (mut requests, mut missing) = (Vec::new(), Vec::new());
    // Node loads what native ones need.
    if code != Package::Native {
        for (request, specifier) in found {
            match resolver.resolve(&path, request, &specifier) {
                Some(to) => requests.push((request, specifier, to)),
                None if is_builtin(&specifier) => {}
                None => missing.push((request, specifier)),
            }
        }
    }
    Some(PackageModule {
        id: id.to_owned(),
        code,
        requests,
        missing,
    })
}
