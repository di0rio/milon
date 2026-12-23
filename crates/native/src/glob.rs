//! Finds test files with the glob syntax Vitest accepts.

use std::path::{Path, PathBuf};

use ignore::{WalkBuilder, WalkState};
use regex::RegexSet;

/// Translates one glob. Handles what test patterns use, including `?(c|m)`, which the
/// common Rust glob crates do not. Without `dot`, wildcards skip names that start with a dot,
/// as `import.meta.glob` does.
pub fn to_regex(glob: &str, dot: bool) -> Result<String, String> {
    let glob = glob.strip_prefix("./").unwrap_or(glob);
    let chars: Vec<char> = glob.chars().collect();
    let mut out = String::from("^");
    // What closes each open group, innermost last.
    let mut groups: Vec<&str> = Vec::new();
    let mut braces = 0;
    let mut i = 0;
    while i < chars.len() {
        let next = chars.get(i + 1);
        let starts_name = i == 0 || matches!(chars[i - 1], '/' | '{' | ',');
        match chars[i] {
            '!' if next == Some(&'(') => return Err(glob.to_owned()),
            c @ ('?' | '*' | '+' | '@') if next == Some(&'(') => {
                out.push_str("(?:");
                groups.push(match c {
                    '?' => ")?",
                    '*' => ")*",
                    '+' => ")+",
                    _ => ")",
                });
                i += 1;
            }
            '*' if next == Some(&'*') => {
                let whole_segment = i == 0 || chars[i - 1] == '/';
                if !dot && whole_segment && chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:[^/.][^/]*/)*");
                    i += 2;
                } else if !dot && whole_segment && i + 2 == chars.len() {
                    out.push_str("(?:[^/.][^/]*(?:/[^/.][^/]*)*)?");
                    i += 1;
                } else if !dot {
                    out.push_str("[^/]*");
                    i += 1;
                } else if whole_segment && chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:[^/]+/)*");
                    i += 2;
                } else {
                    out.push_str(".*");
                    i += 1;
                }
            }
            '*' if !dot && starts_name => out.push_str("(?:[^/.][^/]*)?"),
            '*' => out.push_str("[^/]*"),
            '?' if !dot && starts_name => out.push_str("[^/.]"),
            '?' => out.push_str("[^/]"),
            '|' if !groups.is_empty() => out.push('|'),
            ')' if !groups.is_empty() => out.push_str(groups.pop().unwrap()),
            '{' => {
                out.push_str("(?:");
                braces += 1;
            }
            '}' if braces > 0 => {
                out.push(')');
                braces -= 1;
            }
            ',' if braces > 0 => out.push('|'),
            '[' => {
                let end = chars[i..].iter().position(|&c| c == ']').map(|n| n + i);
                let Some(end) = end else {
                    return Err(glob.to_owned());
                };
                let class: String = chars[i + 1..end].iter().collect();
                out.push('[');
                out.push_str(&class.replacen('!', "^", usize::from(class.starts_with('!'))));
                out.push(']');
                i = end;
            }
            '\\' if next.is_some() => {
                out.push_str(&regex::escape(&next.unwrap().to_string()));
                i += 1;
            }
            c => out.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    out.push('$');
    Ok(out)
}

fn set(globs: &[String]) -> Result<RegexSet, String> {
    let patterns = globs
        .iter()
        .map(|glob| to_regex(glob, true))
        .collect::<Result<Vec<_>, _>>()?;
    RegexSet::new(patterns).map_err(|_| globs.join(", "))
}

pub struct Matcher {
    include: RegexSet,
    exclude: RegexSet,
    sources: RegexSet,
}

impl Matcher {
    /// `Err` holds a glob that is not supported.
    pub fn new(include: &[String], exclude: &[String]) -> Result<Self, String> {
        Ok(Self {
            include: set(include)?,
            exclude: set(exclude)?,
            sources: RegexSet::empty(),
        })
    }

    /// Files of `globs` count when they have tests of their own.
    pub fn with_sources(self, globs: &[String]) -> Result<Self, String> {
        let sources = set(globs)?;
        Ok(Self { sources, ..self })
    }

    /// Whether `file`, somewhere below `dir`, holds tests.
    pub fn has_tests(&self, dir: &Path, file: &Path) -> bool {
        let path = relative(dir, file);
        self.is_test(&path)
            || (self.sources.is_match(&path)
                && !self.exclude.is_match(&path)
                && std::fs::read_to_string(file)
                    .is_ok_and(|text| text.contains("import.meta.vitest")))
    }

    /// `path` is relative to the project folder, with `/`.
    pub fn is_test(&self, path: &str) -> bool {
        self.include.is_match(path) && !self.exclude.is_match(path)
    }

    fn skips_folder(&self, path: &str) -> bool {
        self.exclude.is_match(path) || self.exclude.is_match(&format!("{path}/x"))
    }

    /// Looks below `from`, a folder inside `dir`. Patterns start at `dir`.
    pub fn find(self: &std::sync::Arc<Self>, dir: &Path, from: &Path) -> Vec<PathBuf> {
        let (sender, found) = std::sync::mpsc::channel();
        let (matcher, base) = (self.clone(), dir.to_owned());
        let walk = WalkBuilder::new(from)
            .standard_filters(false)
            .filter_entry(move |entry| {
                entry.depth() == 0
                    || !entry.file_type().is_some_and(|kind| kind.is_dir())
                    || !matcher.skips_folder(&relative(&base, entry.path()))
            })
            .build_parallel();
        walk.run(|| {
            let sender = sender.clone();
            Box::new(move |entry| {
                if let Ok(entry) = entry
                    && entry.file_type().is_some_and(|kind| !kind.is_dir())
                    && self.has_tests(dir, entry.path())
                {
                    let _ = sender.send(entry.into_path());
                }
                WalkState::Continue
            })
        });
        drop(sender);
        let mut files: Vec<_> = found.into_iter().collect();
        files.sort();
        files
    }
}

impl Matcher {
    /// Every folder that can hold code, without what the config excludes.
    pub fn folders(self: &std::sync::Arc<Self>, root: &Path) -> Vec<PathBuf> {
        let (matcher, base) = (self.clone(), root.to_owned());
        WalkBuilder::new(root)
            .standard_filters(false)
            .filter_entry(move |entry| {
                let name = entry.file_name().to_string_lossy();
                entry.depth() == 0
                    || (entry.file_type().is_some_and(|kind| kind.is_dir())
                        && !matches!(name.as_ref(), "node_modules" | ".git" | ".next" | "target")
                        && !matcher.skips_folder(&relative(&base, entry.path())))
            })
            .build()
            .flatten()
            .map(ignore::DirEntry::into_path)
            .collect()
    }
}

/// With `/` on every platform. Paths outside `base` start with `../`.
pub fn relative(base: &Path, path: &Path) -> String {
    let mut up = String::new();
    let mut base = Some(base);
    while let Some(current) = base {
        if let Ok(rest) = path.strip_prefix(current) {
            return up + &slashes(rest);
        }
        up.push_str("../");
        base = current.parent();
    }
    slashes(path)
}

pub fn slashes(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(glob: &str, path: &str) -> bool {
        Matcher::new(&[glob.to_owned()], &[]).unwrap().is_test(path)
    }

    #[test]
    fn default_vitest_pattern() {
        let glob = "**/*.{test,spec}.?(c|m)[jt]s?(x)";
        for path in [
            "a.test.ts",
            "src/a.spec.tsx",
            "src/x/a.test.mjs",
            "a.test.cts",
        ] {
            assert!(matches(glob, path), "{path}");
        }
        for path in ["a.ts", "a.test.json", "atest.ts", "a.test.ts.snap"] {
            assert!(!matches(glob, path), "{path}");
        }
    }

    #[test]
    fn stars_stop_at_folders() {
        assert!(matches("src/*.ts", "src/a.ts"));
        assert!(!matches("src/*.ts", "src/x/a.ts"));
        assert!(matches("src/**", "src/x/a.ts"));
    }

    #[test]
    fn without_dot_wildcards_skip_hidden_names() {
        let regex = regex::Regex::new(&to_regex("**/*.ts", false).unwrap()).unwrap();
        assert!(regex.is_match("a.ts") && regex.is_match("x/a.ts"));
        assert!(!regex.is_match(".a.ts") && !regex.is_match(".x/a.ts"));
    }

    #[test]
    fn excluded_folders_are_not_entered() {
        let matcher = Matcher::new(&[], &["**/node_modules/**".into(), "dist".into()]).unwrap();
        assert!(matcher.skips_folder("a/node_modules"));
        assert!(matcher.skips_folder("dist"));
        assert!(!matcher.skips_folder("src"));
    }

    #[test]
    fn relative_paths_can_leave_the_base() {
        assert_eq!(relative(Path::new("/a/b"), Path::new("/a/c/d")), "../c/d");
    }
}
