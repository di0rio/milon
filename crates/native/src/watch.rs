//! Notices saved files.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _, event::ModifyKind};
use rustc_hash::FxHashSet;
use tokio::sync::mpsc;

use crate::glob::Matcher;

#[derive(Default)]
pub struct Watcher {
    inner: Option<(RecommendedWatcher, mpsc::UnboundedReceiver<PathBuf>)>,
    folders: FxHashSet<PathBuf>,
    pending: BTreeSet<PathBuf>,
}

impl Watcher {
    /// Watches folder by folder, because watching `node_modules` takes thousands of them.
    pub fn follow(&mut self, root: &Path, matcher: &Arc<Matcher>) {
        if self.inner.is_none() {
            let (sender, changes) = mpsc::unbounded_channel();
            let watcher =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    let Ok(event) = event else { return };
                    if matches!(event.kind, EventKind::Access(_)) {
                        return;
                    }
                    // Windows says that a folder changed when a file comes to it or leaves it.
                    // The file has its own event, and the folder must not look like a new one.
                    let content = matches!(
                        event.kind,
                        EventKind::Modify(kind) if !matches!(kind, ModifyKind::Name(_))
                    );
                    for path in event.paths {
                        if !(content && path.is_dir()) {
                            let _ = sender.send(path);
                        }
                    }
                });
            self.inner = watcher.ok().map(|watcher| (watcher, changes));
        }
        self.add(matcher.folders(root));
    }

    pub fn add(&mut self, folders: impl IntoIterator<Item = PathBuf>) {
        let Some((watcher, _)) = &mut self.inner else {
            return;
        };
        for folder in folders {
            if self.folders.insert(folder.clone()) {
                let _ = watcher.watch(&folder, RecursiveMode::NonRecursive);
            }
        }
    }

    /// A folder that came back after it was removed. Its old watch ended with the old one.
    pub fn forget(&mut self, folder: &Path) {
        if let Some((watcher, _)) = &mut self.inner {
            for old in self.folders.extract_if(|it| it.starts_with(folder)) {
                let _ = watcher.unwatch(&old);
            }
        }
    }

    /// Waits for a change, then until nothing changed for `settle`. The caller can drop this
    /// at any point without losing a change.
    pub async fn changes(&mut self, settle: Duration) -> BTreeSet<PathBuf> {
        let Some((_, changes)) = &mut self.inner else {
            return std::future::pending().await;
        };
        loop {
            let next = if self.pending.is_empty() {
                changes.recv().await
            } else {
                match tokio::time::timeout(settle, changes.recv()).await {
                    Ok(next) => next,
                    Err(_) => return std::mem::take(&mut self.pending),
                }
            };
            match next {
                Some(path) => self.pending.insert(path),
                None => return std::future::pending().await,
            };
        }
    }
}
