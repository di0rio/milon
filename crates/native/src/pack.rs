//! All package code in one script on disk. Packages rarely change, so most runs only check
//! dates, and V8 keeps the compiled code next to it.

use std::{
    collections::BTreeMap,
    fmt::Write,
    fs,
    hash::{BuildHasher, Hasher},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rayon::prelude::*;
use rustc_hash::{FxBuildHasher, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::{
    graph::{self, PackageModule},
    resolve::PackageResolver,
    transform::{Package, Request},
};

#[derive(Serialize, Deserialize)]
struct Manifest {
    milon: String,
    script: PathBuf,
    entries: Vec<String>,
    /// Size and modification time of each file.
    files: Vec<(String, u64, u64)>,
    /// What these files ask for and was not installed.
    missing: Vec<(String, Request, String)>,
}

/// Longer than any run between two calls of [`prepare`].
const UNUSED: Duration = Duration::from_hours(24);

fn stamp(path: &str) -> Option<(u64, u64)> {
    let data = fs::metadata(path).ok()?;
    let modified = data.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((data.len(), modified.as_nanos() as u64))
}

/// Names the code that compiles packages, so a script from other code is never used.
fn build() -> String {
    let mut hasher = FxBuildHasher.build_hasher();
    for source in [
        include_str!("expand.rs"),
        include_str!("graph.rs"),
        include_str!("pack.rs"),
        include_str!("resolve.rs"),
        include_str!("transform.rs"),
    ] {
        hasher.write(source.as_bytes());
    }
    format!("{} {:016x}", env!("CARGO_PKG_VERSION"), hasher.finish())
}

/// Returns the script with these packages, and builds it when something changed.
pub fn prepare(cache: &Path, entries: &[String]) -> io::Result<PathBuf> {
    let manifest_path = cache.join("packages.json");
    let old: Option<Manifest> = fs::read(&manifest_path)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok());
    if let Some(old) = &old
        && old.milon == build()
        && old.script.is_file()
        && {
            let known: FxHashSet<_> = old.files.iter().map(|(id, ..)| id.as_str()).collect();
            entries.iter().all(|id| known.contains(id.as_str()))
        }
        && old
            .files
            .par_iter()
            .all(|(path, size, time)| stamp(path) == Some((*size, *time)))
        && {
            let resolver = PackageResolver::default();
            old.missing.par_iter().all(|(id, request, specifier)| {
                resolver
                    .resolve(Path::new(id), *request, specifier)
                    .is_none()
            })
        }
    {
        // Shows `remove_unused` that it is in use. Without this it only goes sooner.
        let _ = fs::File::options()
            .append(true)
            .open(&old.script)
            .and_then(|file| file.set_modified(SystemTime::now()));
        return Ok(old.script.clone());
    }

    // Keeps earlier entries, so running one file and then all of them settles on one script.
    let mut wanted = entries.to_vec();
    if let Some(old) = &old {
        wanted.extend(
            old.entries
                .iter()
                .filter(|id| Path::new(id).is_file())
                .cloned(),
        );
        wanted.sort();
        wanted.dedup();
    }
    let modules = graph::packages(&wanted);
    let code = script(&modules);
    let mut hasher = FxBuildHasher.build_hasher();
    hasher.write(code.as_bytes());
    fs::create_dir_all(cache)?;
    let path = cache.join(format!("packages-{:016x}.js", hasher.finish()));
    write(&path, code.as_bytes())?;
    remove_unused(cache, &path);
    let manifest = Manifest {
        milon: build(),
        script: path.clone(),
        entries: wanted,
        files: modules
            .iter()
            .filter_map(|module| {
                stamp(&module.id).map(|(size, time)| (module.id.clone(), size, time))
            })
            .collect(),
        missing: modules
            .iter()
            .flat_map(|module| {
                module
                    .missing
                    .iter()
                    .map(|(request, specifier)| (module.id.clone(), *request, specifier.clone()))
            })
            .collect(),
    };
    write(&manifest_path, &serde_json::to_vec(&manifest)?)?;
    Ok(path)
}

/// Another milon in the same project can still start workers with an earlier script, so only
/// those that nobody used for a while go.
fn remove_unused(cache: &Path, current: &Path) {
    let current = current.file_name().unwrap_or_default().to_string_lossy();
    for entry in fs::read_dir(cache).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let unused = || {
            let modified = entry.metadata().and_then(|data| data.modified()).ok()?;
            Some(modified.elapsed().ok()? > UNUSED)
        };
        if name.starts_with("packages-")
            && !name.starts_with(&*current)
            && unused().unwrap_or(false)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Two milon processes can write the same file, and a reader must never see half of it.
pub fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, content)?;
    fs::rename(temporary, path)
}

/// `{ preload: [id], modules: { id: [kind, imports, requires, function] } }`, read by `worker.mjs`.
fn script(modules: &[PackageModule]) -> String {
    let quote = |text: &str| serde_json::to_string(text).expect("text is always valid JSON");
    let mut out = format!(
        "({{ preload: {}, modules: {{\n",
        serde_json::to_string(&preload(modules)).expect("text is always valid JSON")
    );
    for module in modules {
        let map = |wanted: &[Request]| {
            let map: BTreeMap<_, _> = module
                .requests
                .iter()
                .filter(|(request, ..)| wanted.contains(request))
                .map(|(_, specifier, to)| (specifier, to))
                .collect();
            serde_json::to_string(&map).expect("text is always valid JSON")
        };
        let imports = map(&[Request::Import, Request::Dynamic]);
        let requires = map(&[Request::Require]);
        let _ = write!(out, "{}: ", quote(&module.id));
        let _ = match &module.code {
            Package::Cjs(code) => writeln!(
                out,
                "['cjs',{imports},{requires},function(exports,require,module,__filename,__dirname,__import){{{code}\n}}],"
            ),
            Package::Esm(code) => writeln!(
                out,
                "['esm',{imports},{requires},function(__vite_ssr_exports__,__vite_ssr_import_meta__,__vite_ssr_import__,__vite_ssr_dynamic_import__,__vite_ssr_exportAll__,__vite_ssr_exportName__){{'use strict';{code}\n}}],"
            ),
            Package::Native => writeln!(out, "['native',{{}},{{}}],"),
        };
    }
    out.push_str("}})");
    out
}

/// Packages that an ES module needs right away but only Node can load, with a wait.
fn preload(modules: &[PackageModule]) -> Vec<&str> {
    let native: FxHashSet<_> = modules
        .iter()
        .filter(|module| module.code == Package::Native && !module.id.ends_with(".node"))
        .map(|module| module.id.as_str())
        .collect();
    let mut ids: Vec<_> = modules
        .iter()
        .flat_map(|module| &module.requests)
        .filter(|(request, specifier, to)| {
            // The worker has its own `vitest`, and another copy cannot start before a test.
            *request == Request::Import && specifier != "vitest" && native.contains(to.as_str())
        })
        .map(|(_, _, to)| to.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("milon-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        /// Returns the id of the package's only file.
        fn package(&self, name: &str, code: &str) -> String {
            let folder = self.0.join("node_modules").join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("package.json"),
                format!(r#"{{"name":"{name}","type":"module","main":"index.js"}}"#),
            )
            .unwrap();
            fs::write(folder.join("index.js"), code).unwrap();
            crate::glob::slashes(&folder.join("index.js"))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_package_installed_later_is_found() {
        let folder = Folder::new("later");
        let cache = folder.0.join("cache");
        let host = folder.package("host", "export { default } from 'peer'\n");
        let before = prepare(&cache, std::slice::from_ref(&host)).unwrap();
        assert_eq!(
            prepare(&cache, std::slice::from_ref(&host)).unwrap(),
            before
        );
        folder.package("peer", "export default 'the peer'\n");
        let after = prepare(&cache, &[host]).unwrap();
        assert!(fs::read_to_string(after).unwrap().contains("the peer"));
    }

    #[test]
    fn a_script_stays_while_another_milon_can_use_it() {
        let folder = Folder::new("shared");
        let cache = folder.0.join("cache");
        let long_ago = |path: &Path| {
            let file = fs::File::options().append(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - UNUSED * 2).unwrap();
        };
        let one = [folder.package("one", "export default 1\n")];
        let first = prepare(&cache, &one).unwrap();
        long_ago(&first);
        // Using it again counts, however old it is.
        assert_eq!(prepare(&cache, &one).unwrap(), first);
        let second = prepare(&cache, &[folder.package("two", "export default 2\n")]).unwrap();
        assert_ne!(second, first);
        assert!(first.is_file());

        long_ago(&first);
        prepare(&cache, &[folder.package("three", "export default 3\n")]).unwrap();
        assert!(!first.is_file());
        assert!(second.is_file());
    }
}
