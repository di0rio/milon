//! All package code in one script on disk. Packages rarely change, so most runs only check
//! dates, and V8 keeps the compiled code next to it.

use std::{
    collections::BTreeMap,
    fmt::Write,
    fs,
    hash::{BuildHasher, Hasher},
    io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use rayon::prelude::*;
use rustc_hash::{FxBuildHasher, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::{
    graph::{self, PackageModule},
    transform::{Package, Request},
};

#[derive(Serialize, Deserialize)]
struct Manifest {
    milon: String,
    script: PathBuf,
    entries: Vec<String>,
    /// Size and modification time of each file.
    files: Vec<(String, u64, u64)>,
}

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
    {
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
    if let Some(old) = old
        && old.script != path
    {
        let _ = fs::remove_file(old.script.with_extension("js.v8"));
        let _ = fs::remove_file(old.script);
    }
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
    };
    write(&manifest_path, &serde_json::to_vec(&manifest)?)?;
    Ok(path)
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
