//! Every file a test can load, already compiled.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use rayon::prelude::*;
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::{
    config::{Project, ResolveOptions},
    expand,
    glob::slashes,
    resolve::{PackageResolver, SourceResolver, Target, Tsconfigs, is_builtin},
    transform::{self, JsxSettings, Package, Request},
};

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
    #[serde(skip)]
    pub sources: Vec<String>,
    #[serde(skip)]
    pub packages: Vec<String>,
    /// Some import was not found, so a new file can fix it.
    #[serde(skip)]
    pub incomplete: bool,
}

pub struct Graph {
    project: Arc<Project>,
    resolver: SourceResolver,
    tsconfigs: Tsconfigs,
    jsx: JsxSettings,
    modules: FxHashMap<String, Arc<Module>>,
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
    pub fn new(project: Arc<Project>, options: &ResolveOptions) -> Result<Self, String> {
        Ok(Self {
            resolver: SourceResolver::new(&project, options)
                .map_err(|pattern| format!("the pattern {pattern} in the config"))?,
            tsconfigs: Tsconfigs::default(),
            jsx: JsxSettings {
                runtime: project.jsx.runtime.clone(),
                import_source: project.jsx.import_source.clone(),
            },
            modules: FxHashMap::default(),
            project,
        })
    }

    /// Compiles whatever these files need and is not known yet. `Err` says what this
    /// engine cannot do.
    pub fn load(&mut self, entries: impl IntoIterator<Item = String>) -> Result<(), String> {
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
            let loaded = missing
                .into_par_iter()
                .map(|id| self.compile(id).map(Arc::new))
                .collect::<Result<Vec<_>, _>>()?;
            for module in loaded {
                self.modules.insert(module.id.clone(), module);
            }
            level = level
                .iter()
                .flat_map(|id| &self.modules[id].sources)
                .filter(|id| seen.insert((*id).clone()))
                .cloned()
                .collect();
        }
        Ok(())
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
            .filter_map(|id| Some(Path::new(id.split('?').next()?).parent()?.to_owned()))
            .collect()
    }

    /// Returns the forgotten ids.
    pub fn forget(&mut self, files: &FxHashSet<String>) -> Vec<String> {
        let ids: Vec<_> = self
            .modules
            .keys()
            .filter(|id| {
                id.split('?')
                    .next()
                    .is_some_and(|file| files.contains(file))
            })
            .cloned()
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

    pub fn resolve(&self, importer: &str, specifier: &str) -> Option<Target> {
        self.resolver.resolve(Path::new(importer), specifier)
    }

    fn compile(&self, id: &str) -> Result<Module, String> {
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
            std::fs::read_to_string(path).map_err(|error| {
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
                Ok(text) => return Ok(value(quote(&text))),
                Err(failed) => return Ok(*failed),
            },
            "url" if extension != "svg" && !STYLES.contains(&extension.as_str()) => {
                return Ok(value(quote(&self.url(file))));
            }
            // Vitest empties stylesheets it does not compile, whatever the suffix.
            _ if STYLES.contains(&extension.as_str()) => {
                if self.project.css {
                    return Err("compiled stylesheets (test.css)".into());
                }
                return Ok(value(self.style(id, &extension)));
            }
            // Any other suffix makes a second copy of a script, as in Vite.
            _ if SCRIPTS.contains(&extension.as_str()) && !special(query) => match read() {
                Ok(text) => text,
                Err(failed) => return Ok(*failed),
            },
            "" | "url" => match extension.as_str() {
                "svg" => match std::fs::read_to_string(path) {
                    Ok(text) if text.len() < self.project.assets_inline_limit => {
                        return Ok(value(inline_svg(&text)));
                    }
                    _ => return Ok(value(quote(&self.url(file)))),
                },
                kind if ASSETS.contains(&kind) => return Ok(value(quote(&self.url(file)))),
                "json" => match read() {
                    Ok(text) => {
                        return Ok(Module {
                            id: id.to_owned(),
                            code: json(&text),
                            ..Module::default()
                        });
                    }
                    Err(failed) => return Ok(*failed),
                },
                kind if SCRIPTS.contains(&kind) => match read() {
                    Ok(text) => text,
                    Err(failed) => return Ok(*failed),
                },
                _ => return Err(format!("importing {file}")),
            },
            _ => return Err(format!("the import suffix ?{query}")),
        };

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
        let result = transform::source(
            path,
            &text,
            &self.jsx,
            tsconfig.as_ref().map(|it| &it.compiler_options),
            &files,
            |specifier| self.link(&mut module, path, specifier),
        );
        match result {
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
            Err(transform::Error::Unsupported(what)) => {
                return Err(format!("{what}, in {file}"));
            }
        }
        Ok(module)
    }

    fn link(&self, module: &mut Module, path: &Path, specifier: &str) -> Option<String> {
        // The test runtime must exist only once, so it does not go with the other packages.
        if specifier == "vitest"
            || specifier.starts_with("vitest/")
            || specifier.starts_with("@vitest/")
        {
            return match self.resolver.resolve(path, specifier)? {
                // Vitest looks for this prefix, and on Windows does not find itself without it.
                Target::Source(id) | Target::Package(id) => {
                    Some(format!("/@fs/{}", id.trim_start_matches('/')))
                }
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
    fn url(&self, file: &str) -> String {
        match file.strip_prefix(&slashes(&self.project.root)) {
            Some(rest) => rest.strip_prefix("/public").unwrap_or(rest).to_owned(),
            None => format!("/@fs{file}"),
        }
    }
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
pub fn packages(entries: &[String]) -> Vec<PackageModule> {
    let resolver = PackageResolver::default();
    let mut seen: FxHashSet<String> = entries.iter().cloned().collect();
    let mut level = entries.to_vec();
    let mut all = Vec::new();
    while !level.is_empty() {
        let loaded: Vec<_> = level
            .par_iter()
            .filter_map(|id| package(&resolver, id))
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
            let text = std::fs::read_to_string(&path).ok()?;
            Package::Cjs(format!("module.exports = JSON.parse({})", quote(&text)))
        }
        "js" | "mjs" | "cjs" => {
            let text = std::fs::read_to_string(&path).ok()?;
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
