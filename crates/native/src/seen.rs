//! What each test file loaded when it last passed, for `--since-last-run`.
//!
//! It compares what milon compiled and not dates: `git stash pop` and `mv` can bring back an old
//! date, and a save without a change gives a new one.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::{
    graph::{Graph, Module},
    pack,
};

#[derive(Default, Serialize, Deserialize)]
pub struct Seen {
    #[serde(skip)]
    path: PathBuf,
    /// Everything that can change every test.
    config: String,
    /// By name, only the ones that passed.
    files: BTreeMap<String, File>,
}

#[derive(Clone, Serialize, Deserialize)]
struct File {
    print: String,
    uses: Uses,
}

/// What nobody can see in the code of a test file.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Uses {
    /// What it imported by a name that only exists at run time.
    pub modules: BTreeSet<String>,
    /// Files whose content counts.
    pub files: BTreeSet<String>,
    /// It also used something that nobody can follow, so it always runs.
    #[serde(skip)]
    pub unclear: bool,
}

impl Seen {
    pub fn read(cache: &Path, config: String) -> Self {
        let path = cache.join("last-run.json");
        let old = fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Self>(&text).ok())
            .filter(|old| old.config == config);
        Self {
            path,
            config,
            files: old.map(|old| old.files).unwrap_or_default(),
        }
    }

    /// After a run without `--since-last-run`: what failed there must not be left out later.
    pub fn forget(cache: &Path, failed: impl Iterator<Item = String>) {
        let path = cache.join("last-run.json");
        let old = fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Self>(&text).ok());
        if let Some(mut seen) = old {
            seen.path = path;
            failed.for_each(|name| seen.failed(&name));
            seen.write();
        }
    }

    pub fn uses(&self, name: &str) -> Option<&Uses> {
        self.files.get(name).map(|file| &file.uses)
    }

    pub fn is_same(&self, name: &str, print: &str) -> bool {
        self.files.get(name).is_some_and(|file| file.print == print)
    }

    pub fn passed(&mut self, name: String, print: String, uses: Uses) {
        self.files.insert(name, File { print, uses });
    }

    /// It runs next time, whatever changes until then.
    pub fn failed(&mut self, name: &str) {
        self.files.remove(name);
    }

    /// Forgets files that are gone.
    pub fn only(&mut self, names: &BTreeSet<String>) {
        self.files.retain(|name, _| names.contains(name));
    }

    /// A cache that cannot be written only costs time.
    pub fn write(&self) {
        if let Ok(text) = serde_json::to_vec(self) {
            let _ = pack::write(&self.path, &text);
        }
    }
}

/// The names in the `__mocks__` of each folder. `vi.mock()` takes a file there once it exists.
#[derive(Default)]
pub struct Mocks(BTreeMap<PathBuf, Vec<String>>);

impl Mocks {
    pub fn near(&mut self, folder: &Path) -> &[String] {
        self.0.entry(folder.to_owned()).or_insert_with(|| {
            let found = fs::read_dir(folder.join("__mocks__")).into_iter().flatten();
            let names = found.flatten().map(|it| it.file_name());
            let mut names: Vec<_> = names.map(|it| it.to_string_lossy().into_owned()).collect();
            names.sort_unstable();
            names
        })
    }
}

/// Changes with any code that `entries` load. `more` is what else decides about the tests.
pub fn print(
    graph: &Graph,
    entries: impl IntoIterator<Item = String>,
    more: &str,
    mocks: &mut Mocks,
) -> String {
    let mut ids: Vec<_> = graph.reachable(entries).into_iter().collect();
    ids.sort_unstable();
    let mut hasher = Sha1::new();
    hasher.update(more);
    for module in ids.into_iter().filter_map(|id| graph.get(id)) {
        let Module {
            id,
            code,
            // Without it, tests that look at places in the code would not run.
            map,
            resolved,
            error,
            ..
        } = &**module;
        let mocks = Path::new(id).parent().map(|folder| mocks.near(folder));
        hasher.update(format!(
            "\0{id}\0{code}\0{map}\0{resolved:?}\0{error:?}\0{mocks:?}"
        ));
    }
    let bytes = hasher.finalize();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The Node.js that runs the tests.
pub fn node() -> Option<String> {
    let output = std::process::Command::new("node").arg("--version").output();
    String::from_utf8(output.ok()?.stdout).ok()
}

/// Changes with the content of these files.
pub fn contents(files: &BTreeSet<String>) -> String {
    let all = files
        .iter()
        .map(|it| (it, pack::content(Path::new(it)).ok()));
    format!("{:?}", all.collect::<Vec<_>>())
}

/// The snapshots of a test file. Someone can change them by hand.
pub fn snapshots(test: &Path) -> String {
    let (Some(folder), Some(name)) = (test.parent(), test.file_name()) else {
        return String::new();
    };
    let path = folder
        .join("__snapshots__")
        .join(format!("{}.snap", name.to_string_lossy()));
    format!("{:?}", pack::content(&path).ok())
}
