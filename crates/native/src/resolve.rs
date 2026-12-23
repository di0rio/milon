//! Finds the file behind an import, the way Vite does for the project's code and the way
//! Node does inside packages.

use std::path::Path;

use oxc_resolver::{
    ModuleType, ResolveOptions, Resolver, TsConfig, TsconfigDiscovery, TsconfigOptions,
    TsconfigReferences,
};
use regex::Regex;
use rustc_hash::FxHashMap;

use crate::{
    config::{self, Pattern, Project},
    glob::slashes,
    transform::Request,
};

pub const NODE_BUILTINS: [&str; 56] = [
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
    "test",
    "sqlite",
];

pub fn is_builtin(specifier: &str) -> bool {
    // `test` and `sqlite` exist only with the prefix.
    specifier.starts_with("node:")
        || (NODE_BUILTINS.contains(&specifier) && !matches!(specifier, "test" | "sqlite"))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// The project's own code. Can end in a query such as `?raw`.
    Source(String),
    Package(String),
    Builtin,
}

pub struct SourceResolver {
    resolver: Resolver,
    aliases: Vec<(Find, String)>,
    dedupe: Vec<String>,
    inline: Vec<Find>,
    inline_all: bool,
    root: String,
}

enum Find {
    Text(String),
    Regex(Regex),
}

impl Find {
    fn new(pattern: &Pattern) -> Result<Self, String> {
        Ok(match (pattern, pattern.regex()?) {
            (_, Some(regex)) => Self::Regex(regex),
            (Pattern::Text { text }, _) => Self::Text(text.clone()),
            (Pattern::Regex { source, .. }, None) => return Err(source.clone()),
        })
    }

    fn replace(&self, specifier: &str, to: &str) -> Option<String> {
        match self {
            Self::Text(text) => {
                let rest = specifier.strip_prefix(text.as_str())?;
                // As in Vite, `@` matches `@/a` but not `@scope/a`.
                (rest.is_empty() || rest.starts_with('/') || text.ends_with('/'))
                    .then(|| format!("{to}{rest}"))
            }
            Self::Regex(regex) => regex
                .is_match(specifier)
                .then(|| regex.replace(specifier, to).into_owned()),
        }
    }
}

fn conditions(options: &config::ResolveOptions) -> Vec<String> {
    let mut names: Vec<_> = options
        .conditions
        .iter()
        .map(|name| match name.as_str() {
            "development|production" => "development".to_owned(),
            name => name.to_owned(),
        })
        .collect();
    names.push("import".into());
    names
}

impl SourceResolver {
    pub fn new(project: &Project, options: &config::ResolveOptions) -> Result<Self, String> {
        let tsconfig = project.root.join("tsconfig.json");
        let alias = |from: &str, to: &[&str]| {
            (
                from.to_owned(),
                to.iter().map(|&it| it.to_owned()).collect(),
            )
        };
        let resolver = Resolver::new(ResolveOptions {
            condition_names: conditions(options),
            extensions: options.extensions.clone(),
            // Vite falls back to `main` after the configured fields.
            main_fields: options
                .main_fields
                .iter()
                .cloned()
                .chain(["main".into()])
                .collect(),
            symlinks: !options.preserve_symlinks,
            extension_alias: vec![
                alias(".js", &[".js", ".ts", ".tsx"]),
                alias(".jsx", &[".jsx", ".tsx"]),
                alias(".mjs", &[".mjs", ".mts"]),
                alias(".cjs", &[".cjs", ".cts"]),
            ],
            tsconfig: (project.tsconfig_paths && tsconfig.is_file()).then_some({
                TsconfigDiscovery::Manual(TsconfigOptions {
                    config_file: tsconfig,
                    references: TsconfigReferences::Auto,
                })
            }),
            ..ResolveOptions::default()
        });
        Ok(Self {
            resolver,
            aliases: project
                .alias
                .iter()
                // Vite's own client is not used here.
                .filter(|alias| !alias.replacement.contains("vite/dist/client"))
                // JavaScript writes groups as `$1`, and Rust would read `$1/x` the same way
                // but `$1x` as a group named `1x`.
                .map(|it| Ok((Find::new(&it.find)?, braces(&it.find, &it.replacement))))
                .collect::<Result<_, String>>()?,
            dedupe: options.dedupe.clone(),
            inline: project
                .inline
                .iter()
                .map(Find::new)
                .collect::<Result<_, _>>()?,
            inline_all: project.inline_all,
            root: slashes(&project.root),
        })
    }

    /// What the first matching alias turns the text into.
    pub fn alias(&self, specifier: &str) -> Option<String> {
        self.aliases
            .iter()
            .find_map(|(find, to)| find.replace(specifier, to))
    }

    pub fn resolve(&self, importer: &Path, specifier: &str) -> Option<Target> {
        let aliased = self.alias(specifier);
        let specifier = aliased.as_deref().unwrap_or(specifier);
        if specifier.starts_with("node:") {
            return Some(Target::Builtin);
        }
        let specifier = specifier.strip_prefix("/@fs").unwrap_or(specifier);
        let (path, query) = match specifier.find('?') {
            Some(at) => specifier.split_at(at),
            None => (specifier, ""),
        };
        let directory = importer.parent().unwrap_or(importer);
        let from_root = path
            .starts_with('/')
            .then(|| {
                self.resolver
                    .resolve(directory, &format!("{}{path}", self.root))
                    .ok()
            })
            .flatten();
        let directory = if self.is_deduped(path) {
            Path::new(&self.root)
        } else {
            directory
        };
        let found = from_root.or_else(|| self.resolver.resolve(directory, path).ok());
        let Some(found) = found else {
            return is_builtin(path).then_some(Target::Builtin);
        };
        let file = slashes(found.path());
        Some(if self.is_package(&file) {
            Target::Package(file)
        } else {
            Target::Source(file + query)
        })
    }

    /// Sorts a file that Vite found.
    pub fn target(&self, id: String) -> Target {
        if is_builtin(&id) {
            Target::Builtin
        } else if self.is_package(&id) {
            Target::Package(id)
        } else {
            Target::Source(id)
        }
    }

    /// Files appeared, so what was missing may be there now.
    pub fn clear(&self) {
        self.resolver.clear_cache();
    }

    fn is_deduped(&self, specifier: &str) -> bool {
        self.dedupe.iter().any(|name| {
            specifier
                .strip_prefix(name.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    }

    fn is_package(&self, file: &str) -> bool {
        file.contains("/node_modules/")
            && !self.inline_all
            && !self.inline.iter().any(|find| match find {
                Find::Text(name) => file.contains(&format!("/node_modules/{name}")),
                Find::Regex(regex) => regex.is_match(file),
            })
    }
}

fn braces(find: &Pattern, replacement: &str) -> String {
    match find {
        Pattern::Text { .. } => replacement.to_owned(),
        Pattern::Regex { .. } => Regex::new(r"\$(\d)")
            .unwrap()
            .replace_all(replacement, "$${$1}")
            .into_owned(),
    }
}

/// Node's own rules, for imports between packages.
pub struct PackageResolver {
    import: Resolver,
    require: Resolver,
}

impl Default for PackageResolver {
    fn default() -> Self {
        let options = |kind: &str| ResolveOptions {
            condition_names: ["node", kind, "module-sync", "node-addons"]
                .map(str::to_owned)
                .into(),
            extensions: [".js", ".json", ".node"].map(str::to_owned).into(),
            main_fields: vec!["main".into()],
            module_type: true,
            ..ResolveOptions::default()
        };
        let import = Resolver::new(options("import"));
        Self {
            require: import.clone_with_options(options("require")),
            import,
        }
    }
}

impl PackageResolver {
    pub fn resolve(&self, importer: &Path, request: Request, specifier: &str) -> Option<String> {
        if is_builtin(specifier) {
            return None;
        }
        let resolver = match request {
            Request::Import | Request::Dynamic => &self.import,
            Request::Require => &self.require,
        };
        let found = resolver.resolve(importer.parent()?, specifier).ok()?;
        Some(slashes(found.path()))
    }

    /// Whether Node loads the file as an ES module. `None` when only its code can tell.
    pub fn is_module(&self, path: &Path) -> Option<bool> {
        match path.extension()?.to_str()? {
            "mjs" => return Some(true),
            "cjs" => return Some(false),
            _ => {}
        }
        let found = self.import.resolve(path.parent()?, path.to_str()?).ok()?;
        (found.module_type() == Some(ModuleType::Module)).then_some(true)
    }
}

/// Compiler options by folder, because each package of a monorepo can have its own.
#[derive(Default)]
pub struct Tsconfigs {
    resolver: Resolver,
    by_folder: std::sync::Mutex<FxHashMap<std::path::PathBuf, Option<std::sync::Arc<TsConfig>>>>,
}

impl Tsconfigs {
    pub fn of(&self, file: &Path) -> Option<std::sync::Arc<TsConfig>> {
        let folder = file.parent()?;
        if let Some(known) = self.by_folder.lock().unwrap().get(folder) {
            return known.clone();
        }
        let found = folder
            .ancestors()
            .map(|folder| folder.join("tsconfig.json"))
            .find(|path| path.is_file())
            .and_then(|path| self.resolver.resolve_tsconfig(path).ok());
        self.by_folder
            .lock()
            .unwrap()
            .insert(folder.to_owned(), found.clone());
        found
    }
}
