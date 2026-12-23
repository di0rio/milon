//! Which files changed, for `--changed`.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

use milon_core::engine::real_path;

#[derive(Debug, PartialEq)]
pub enum Changed {
    /// This file can change the result of any test.
    Everything(String),
    /// Absolute paths, with `/`. Some of them can be gone.
    Files(Vec<String>),
}

/// The files that are not committed, and with `since` also the commits after that branch or
/// commit was left.
pub fn changed(root: &Path, since: Option<&str>) -> Result<Changed, String> {
    let failed = |error: std::io::Error| format!("cannot read {}: {error}", root.display());
    let root = real_path(root).map_err(failed)?;
    let top = git(&root, &["rev-parse", "--show-toplevel"])?;
    let top = real_path(Path::new(top.trim_end())).map_err(failed)?;

    let mut paths = Vec::new();
    // Without renames, the old name counts as deleted, and its tests run.
    let status = [
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ];
    for entry in split(&git(&top, &status)?) {
        // Two letters and a space come first. A folder here is another repository.
        if let Some(path) = entry.get(3..)
            && !(entry.starts_with("??") && path.ends_with('/'))
        {
            paths.push(path.to_owned());
        }
    }
    if let Some(since) = since {
        // It would be read as an option.
        if since.is_empty() || since.starts_with('-') {
            return Err(format!("\"{since}\" is not a branch or commit"));
        }
        let range = format!("{since}...HEAD");
        let names = git(
            &top,
            &["diff", "--name-only", "-z", "--no-renames", &range, "--"],
        )?;
        paths.extend(split(&names).map(str::to_owned));
    }
    paths.sort();
    paths.dedup();

    Ok(sort_out(
        paths.iter().map(|path| top.join(path)),
        &root,
        &top,
    ))
}

/// The files that someone names, for `milon related`. They are relative to the current folder,
/// as the shell completes them.
pub fn named(root: &Path, files: &[String]) -> Result<Changed, String> {
    let failed = |path: &Path, error| format!("cannot read {}: {error}", path.display());
    let root = real_path(root).map_err(|error| failed(root, error))?;
    let files = files.iter().map(|file| {
        let file = Path::new(file);
        real_path(file).map_err(|error| failed(file, error))
    });
    let files: Vec<_> = files.collect::<Result<_, _>>()?;
    Ok(sort_out(files, &root, &root))
}

fn sort_out(paths: impl IntoIterator<Item = PathBuf>, root: &Path, top: &Path) -> Changed {
    let mut files = Vec::new();
    for path in paths {
        if decides_everything(&path, root) {
            let shown = path.strip_prefix(top).unwrap_or(&path);
            return Changed::Everything(shown.display().to_string());
        }
        files.push(slashes(&path));
    }
    Changed::Files(files)
}

/// Dependencies, compiler settings and variables. Only the engine knows the config of Vitest
/// and what it imports.
fn decides_everything(path: &Path, root: &Path) -> bool {
    const NAMES: [&str; 8] = [
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "pnpm-workspace.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ];
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let name = name.to_string_lossy();
    let decides = NAMES.contains(&&*name)
        || (name.starts_with("tsconfig") && name.ends_with(".json"))
        || name.starts_with(".env");
    // A submodule is a folder, and git does not say what changed in it.
    path.is_dir() || (decides && (root.starts_with(folder) || folder.starts_with(root)))
}

fn slashes(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    }
}

fn split(output: &str) -> impl Iterator<Item = &str> {
    output.split('\0').filter(|part| !part.is_empty())
}

fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(folder)
        .args(args)
        // Reading must not get in the way of a commit in another terminal.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => "--changed needs git, which was not found in PATH".to_owned(),
            _ => format!("could not start git: {error}"),
        })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let mut message = format!("git: {}", error.lines().next().unwrap_or("failed"));
    if args[0] == "diff" {
        message += "\nIn CI, the checkout can lack older commits. With actions/checkout, set `fetch-depth: 0`";
    }
    Err(message)
}
