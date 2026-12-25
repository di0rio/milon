//! All package code in one script on disk. Packages rarely change, so most runs only check
//! dates, and V8 keeps the compiled code next to it.

use std::{
    collections::{BTreeMap, BTreeSet},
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
    probe,
    resolve::PackageResolver,
    transform::{Package, Request},
};

#[derive(Serialize, Deserialize)]
struct Manifest {
    milon: String,
    /// See [`probe::installed`].
    installed: String,
    script: PathBuf,
    /// Its size, because a disk can lose the end of a file.
    length: u64,
    entries: Vec<String>,
    files: Vec<PackageFile>,
    /// What these files ask for and was not installed.
    missing: Vec<(String, Request, String)>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PackageFile {
    path: String,
    /// Size and modification time, which are quick to compare.
    stamp: (u64, u64),
    /// An install gives new dates to the same files.
    content: u64,
}

impl PackageFile {
    fn new(path: &str) -> Option<Self> {
        Some(Self {
            path: path.to_owned(),
            stamp: stamp(path)?,
            content: content(Path::new(path)).ok()?,
        })
    }

    /// The same file as it is on disk now, or `None` when it says something else.
    fn again(&self) -> Option<Self> {
        if stamp(&self.path)? == self.stamp {
            return Some(self.clone());
        }
        Self::new(&self.path).filter(|new| new.content == self.content)
    }
}

pub fn content(path: &Path) -> io::Result<u64> {
    let mut hasher = FxBuildHasher.build_hasher();
    hasher.write(&fs::read(path)?);
    Ok(hasher.finish())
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
        include_str!("mocks.rs"),
        include_str!("pack.rs"),
        include_str!("resolve.rs"),
        include_str!("transform.rs"),
    ] {
        hasher.write(source.as_bytes());
    }
    format!("{} {:016x}", env!("CARGO_PKG_VERSION"), hasher.finish())
}

/// Returns the script with these packages, and builds it when something changed.
pub fn prepare(
    cache: &Path,
    installed: &str,
    conditions: &[String],
    entries: &[String],
) -> io::Result<PathBuf> {
    let resolver = PackageResolver::new(conditions);
    let installed = format!("{installed} {}", conditions.join(" "));
    let manifest_path = cache.join("packages.json");
    let mut old: Option<Manifest> = fs::read(&manifest_path)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok());
    if let Some(old) = &mut old
        && old.milon == build()
        && old.installed == installed
        && fs::metadata(&old.script).is_ok_and(|it| it.len() == old.length)
        && {
            let known: FxHashSet<_> = old.files.iter().map(|it| it.path.as_str()).collect();
            entries.iter().all(|id| known.contains(id.as_str()))
        }
        && let Some(files) = old
            .files
            .par_iter()
            .map(PackageFile::again)
            .collect::<Option<Vec<_>>>()
        && old.missing.par_iter().all(|(id, request, specifier)| {
            resolver
                .resolve(Path::new(id), *request, specifier)
                .is_none()
        })
    {
        let moved = files
            .iter()
            .zip(&old.files)
            .any(|(a, b)| a.stamp != b.stamp);
        if moved {
            old.files = files;
            // Without this, the next run reads them all again.
            let _ = write(&manifest_path, &serde_json::to_vec(old)?);
        }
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
    let modules = graph::packages(&resolver, &wanted);
    let code = script(&modules);
    let mut hasher = FxBuildHasher.build_hasher();
    hasher.write(code.as_bytes());
    probe::create_folder(cache)?;
    let path = cache.join(format!("packages-{:016x}.js", hasher.finish()));
    write(&path, code.as_bytes())?;
    remove_unused(cache, &path);
    let manifest = Manifest {
        milon: build(),
        installed,
        script: path.clone(),
        length: code.len() as u64,
        entries: wanted,
        files: modules
            .iter()
            .map(|module| module.id.clone())
            .chain(package_files(&modules))
            .collect::<Vec<_>>()
            .par_iter()
            .filter_map(|path| PackageFile::new(path))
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

/// Every `package.json` that can say which file of a package an import means.
fn package_files(modules: &[PackageModule]) -> Vec<String> {
    let folders: BTreeSet<_> = modules
        .iter()
        .flat_map(|module| {
            let folders = Path::new(&module.id).ancestors().skip(1);
            folders.take_while(|it| !it.ends_with("node_modules"))
        })
        .collect();
    let files = folders.iter().map(|it| it.join("package.json"));
    files
        .filter(|it| it.is_file())
        .map(|it| crate::glob::slashes(&it))
        .collect()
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
        let before = prepare(&cache, "", &[], std::slice::from_ref(&host)).unwrap();
        assert_eq!(
            prepare(&cache, "", &[], std::slice::from_ref(&host)).unwrap(),
            before
        );
        folder.package("peer", "export default 'the peer'\n");
        let after = prepare(&cache, "", &[], &[host]).unwrap();
        assert!(fs::read_to_string(after).unwrap().contains("the peer"));
    }

    #[test]
    fn a_package_that_names_another_file_is_compiled_again() {
        let folder = Folder::new("main");
        let cache = folder.0.join("cache");
        folder.package("peer", "export default 'old'\n");
        let host = [folder.package("host", "export { default } from 'peer'\n")];
        prepare(&cache, "", &[], &host).unwrap();
        let peer = folder.0.join("node_modules/peer");
        fs::write(peer.join("new.js"), "export default 'the new one'\n").unwrap();
        fs::write(
            peer.join("package.json"),
            r#"{"type":"module","main":"new.js"}"#,
        )
        .unwrap();
        let after = prepare(&cache, "", &[], &host).unwrap();
        assert!(fs::read_to_string(after).unwrap().contains("the new one"));
    }

    #[test]
    fn a_cut_script_is_written_again() {
        let folder = Folder::new("cut");
        let cache = folder.0.join("cache");
        let one = [folder.package("one", "export default 1\n")];
        let script = prepare(&cache, "", &[], &one).unwrap();
        let whole = fs::read(&script).unwrap();
        fs::write(&script, &whole[..whole.len() / 2]).unwrap();
        assert_eq!(
            fs::read(prepare(&cache, "", &[], &one).unwrap()).unwrap(),
            whole
        );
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
        let first = prepare(&cache, "", &[], &one).unwrap();
        long_ago(&first);
        // Using it again counts, however old it is.
        assert_eq!(prepare(&cache, "", &[], &one).unwrap(), first);
        let second = prepare(
            &cache,
            "",
            &[],
            &[folder.package("two", "export default 2\n")],
        )
        .unwrap();
        assert_ne!(second, first);
        assert!(first.is_file());

        long_ago(&first);
        prepare(
            &cache,
            "",
            &[],
            &[folder.package("three", "export default 3\n")],
        )
        .unwrap();
        assert!(!first.is_file());
        assert!(second.is_file());
    }

    #[test]
    fn a_new_install_of_the_same_files_changes_nothing() {
        let folder = Folder::new("dates");
        let cache = folder.0.join("cache");
        let one = [folder.package("one", "export default 1\n")];
        let first = prepare(&cache, "lockfile", &[], &one).unwrap();
        // Of the same size, as another size means a damaged file.
        let mark = "x".repeat(fs::read(&first).unwrap().len());
        fs::write(&first, &mark).unwrap();
        let file = fs::File::options().append(true).open(&one[0]).unwrap();
        file.set_modified(SystemTime::now() - UNUSED).unwrap();
        let still_here = |path: &Path| fs::read_to_string(path).unwrap() == mark;
        assert!(still_here(&prepare(&cache, "lockfile", &[], &one).unwrap()));

        // Then another copy of a dependency can be the one that is found.
        assert!(!still_here(&prepare(&cache, "another", &[], &one).unwrap()));
    }

    #[test]
    fn a_change_that_keeps_the_size_is_seen() {
        let folder = Folder::new("size");
        let cache = folder.0.join("cache");
        prepare(
            &cache,
            "",
            &[],
            &[folder.package("one", "export default 1\n")],
        )
        .unwrap();
        let two = folder.package("one", "export default 2\n");
        let file = fs::File::options().append(true).open(&two).unwrap();
        file.set_modified(SystemTime::now() - UNUSED).unwrap();
        let script = prepare(&cache, "", &[], &[two]).unwrap();
        assert!(fs::read_to_string(script).unwrap().contains("= 2"));
    }
}
