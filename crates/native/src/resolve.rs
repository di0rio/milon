//! Finds the file behind an import, the way Vite does for the project's code and the way
//! Node does inside packages.

use std::{
    path::Path,
    sync::{Arc, LazyLock, Mutex},
};

use oxc_resolver::{ModuleType, ResolveOptions, Resolver, TsConfig, TsconfigDiscovery};
use regex::Regex;
use rustc_hash::FxHashMap;

use crate::{
    config::{Pattern, Project},
    glob::slashes,
    graph::is_asset,
    transform::{self, Request},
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

/// Marks a file that the code named by its address in the public folder.
pub const PUBLIC: &str = "milon-public";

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
    external: Vec<Find>,
    root: String,
    public: Option<String>,
    /// In a DOM, a package such as `punycode` replaces the module of Node.js.
    dom: bool,
    packages: PackageResolver,
    /// Whether Node.js can load these files of packages, as far as it was asked.
    loadable: Mutex<FxHashMap<String, bool>>,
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

    /// Whether a name of a package, or an expression, stands for this file.
    fn is_in(&self, file: &str) -> bool {
        match self {
            Self::Text(name) => file.contains(&format!("/node_modules/{name}")),
            Self::Regex(regex) => regex.is_match(file),
        }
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

impl SourceResolver {
    pub fn new(project: &Project, dom: bool) -> Result<Self, String> {
        let options = if dom { &project.client } else { &project.ssr };
        let alias = |from: &str, to: &[&str]| {
            (
                from.to_owned(),
                to.iter().map(|&it| it.to_owned()).collect(),
            )
        };
        let resolver = Resolver::new(ResolveOptions {
            condition_names: [&options.conditions[..], &["import".into()]].concat(),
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
            // Of the importer, because each package of a monorepo can have its own.
            // A file that no `tsconfig.json` includes has no `paths`, as in Vite.
            tsconfig: project
                .tsconfig_paths
                .then_some(TsconfigDiscovery::AutoStrict),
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
            external: project
                .external
                .iter()
                .map(Find::new)
                .collect::<Result<_, _>>()?,
            root: slashes(&project.root),
            public: project.public_dir.as_deref().map(slashes),
            dom,
            packages: PackageResolver::default(),
            loadable: Mutex::default(),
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
        if specifier.starts_with("node:") || (!self.dom && is_builtin(specifier)) {
            return Some(Target::Builtin);
        }
        let specifier = specifier.strip_prefix("/@fs").unwrap_or(specifier);
        // `/@fs/C:/x` on Windows.
        let specifier = specifier
            .strip_prefix('/')
            .filter(|it| cfg!(windows) && it.as_bytes().get(1) == Some(&b':'))
            .unwrap_or(specifier);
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
        let found = from_root.or_else(|| {
            let found = if self.is_deduped(path) {
                self.resolver.resolve(&self.root, path)
            } else {
                self.resolver.resolve_file(importer, path)
            };
            found.ok()
        });
        let Some(found) = found else {
            if let Some(public) = self.public.as_ref().filter(|_| path.starts_with('/')) {
                let file = format!("{public}{path}");
                // As in Vite, code there is no module, and a relative path to the same file has
                // another address.
                if (query == "?url" || (query.is_empty() && is_asset(&file)))
                    && Path::new(&file).is_file()
                {
                    return Some(Target::Source(format!("{file}?{PUBLIC}")));
                }
            }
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
        if self.inline_all || self.inline.iter().any(|it| it.is_in(file)) {
            return false;
        }
        self.external.iter().any(|it| it.is_in(file))
            || (file.contains("/node_modules/") && self.is_loadable(file))
    }

    /// Vitest compiles what Node.js would not load, like code of the project.
    fn is_loadable(&self, file: &str) -> bool {
        static NAMED_ES: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\.(?:\w+-)?esm?(?:-\w+)?\.js$|/esm?/").unwrap());
        let path = Path::new(file);
        match path.extension().and_then(|it| it.to_str()) {
            Some("mjs" | "cjs" | "node" | "wasm" | "json") => return true,
            Some("js") if file.ends_with(".cjs.js") => return true,
            Some("js") => {}
            _ => return false,
        }
        if let Some(&known) = self.loadable.lock().unwrap().get(file) {
            return known;
        }
        let loadable = self.packages.is_module(path) == Some(true)
            || (!NAMED_ES.is_match(file)
                && !crate::read_code(path).is_ok_and(|text| transform::is_module(&text)));
        self.loadable
            .lock()
            .unwrap()
            .insert(file.to_owned(), loadable);
        loadable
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
        Self::new(&[])
    }
}

impl PackageResolver {
    /// `conditions` are the ones that `node` gets with `--conditions`.
    pub fn new(conditions: &[String]) -> Self {
        let options = |kind: &str| ResolveOptions {
            condition_names: ["node", kind, "module-sync", "node-addons"]
                .map(str::to_owned)
                .into_iter()
                .chain(conditions.iter().cloned())
                .collect(),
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
        // A package without a `package.json` does not take the type of the project around it.
        let package = found.package_json()?.directory();
        let inside = path.strip_prefix(package).ok()?;
        (found.module_type() == Some(ModuleType::Module)
            && !inside.iter().any(|it| it == "node_modules"))
        .then_some(true)
    }
}

/// Compiler options by file, because each package of a monorepo can have its own, and a
/// `tsconfig.json` can leave some files to others that it names in `references`.
pub struct Tsconfigs(Resolver);

impl Default for Tsconfigs {
    fn default() -> Self {
        Self(Resolver::new(ResolveOptions {
            tsconfig: Some(TsconfigDiscovery::Auto),
            ..ResolveOptions::default()
        }))
    }
}

impl Tsconfigs {
    pub fn of(&self, file: &Path) -> Option<Arc<TsConfig>> {
        self.0.find_tsconfig(file).ok()?
    }
}
