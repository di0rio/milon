//! Finds test files with the glob syntax Vitest accepts.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use ignore::{WalkBuilder, WalkState};
use regex::RegexSet;

/// Translates one glob. Handles what test patterns use, including `?(c|m)`, which the
/// common Rust glob crates do not. Without `dot`, wildcards skip names that start with a dot,
/// as `import.meta.glob` does.
pub fn to_regex(glob: &str, dot: bool) -> Result<String, String> {
    let glob = glob.trim_start_matches("./");
    // Any number of folders, twice, is still any number of folders.
    let mut parts: Vec<&str> = glob.split('/').collect();
    parts.dedup_by(|a, b| *a == "**" && a == b);
    let glob = &parts.join("/");
    let chars: Vec<char> = glob.chars().collect();
    let mut out = String::new();
    // What closes each open group, innermost last, and whether a `+` can repeat it.
    let mut groups: Vec<(&str, bool)> = Vec::new();
    // For each open brace, whether it has a comma. Without one it is not a list.
    let mut braces: Vec<bool> = Vec::new();
    // Where `out` ended after the last group or class. A `+` right there repeats it.
    let mut closed = usize::MAX;
    let mut i = 0;
    while i < chars.len() {
        let next = chars.get(i + 1);
        let starts_name = i == 0 || matches!(chars[i - 1], '/' | '{' | ',');
        match chars[i] {
            // At the start it takes files away from the other globs.
            '!' if i == 0 || next == Some(&'(') => return Err(glob.to_owned()),
            '?' | '*' | '+' | '@'
                if next == Some(&'(') && matches!(chars.get(i + 2), Some('?' | ')')) =>
            {
                return Err(glob.to_owned());
            }
            c @ ('?' | '*' | '+' | '@') if next == Some(&'(') => {
                out.push_str("(?:");
                let close = match c {
                    '?' => ")?",
                    '*' => ")*",
                    '+' => ")+",
                    _ => ")",
                };
                groups.push((close, c == '@'));
                i += 1;
            }
            '(' if next == Some(&'?') => return Err(glob.to_owned()),
            '(' => {
                out.push_str("(?:");
                groups.push((")", true));
            }
            // picomatch does not escape both.
            '$' | '^' | '+' if next == Some(&chars[i]) => return Err(glob.to_owned()),
            '+' if out.len() == closed || !groups.is_empty() => out.push('+'),
            '?' if out.len() == closed && chars[i - 1] == ')' => out.push('?'),
            '*' if next == Some(&'*') => {
                // Next to a group or to more stars, they mean other things in other places.
                let before = i.checked_sub(1).map(|at| chars[at]);
                if !groups.is_empty()
                    || matches!(chars.get(i + 2), Some('(' | '{' | '*'))
                    || matches!(chars.get(i + 2..i + 4), Some(['?' | '+' | '@' | '!', '(']))
                    || matches!(before, Some('(' | ')'))
                {
                    return Err(glob.to_owned());
                }
                let in_list = !braces.is_empty();
                let whole_segment = match before {
                    None | Some('/' | '{') => true,
                    Some(',') => in_list,
                    _ => false,
                };
                let ends = match chars.get(i + 2) {
                    None => true,
                    Some('}' | ',') => in_list,
                    _ => false,
                };
                if !dot && whole_segment && chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:[^/.][^/]*/)*");
                    i += 2;
                } else if !dot && whole_segment && i + 2 == chars.len() {
                    // The folder itself too, unless a star names it.
                    if i > 1 && !matches!(chars[i - 2], '*' | '/') {
                        out.pop();
                        out.push_str("(?:/|(?:/[^/.][^/]*)+)?");
                    } else {
                        out.push_str("(?:[^/.][^/]*(?:/[^/.][^/]*)*)?");
                    }
                    i += 1;
                } else if !dot && starts_name {
                    out.push_str(visible(chars.get(i + 2), glob)?);
                    i += 1;
                } else if !dot {
                    out.push_str("[^/]*");
                    i += 1;
                } else if whole_segment && chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:[^/]+/)*");
                    i += 2;
                } else if whole_segment && ends {
                    // The folder itself too, unless a star names it.
                    if i > 1 && chars[i - 1] == '/' && !matches!(chars[i - 2], '*' | '/') {
                        out.pop();
                        out.push_str("(?:/.*)?");
                    } else {
                        out.push_str(".*");
                    }
                    i += 1;
                } else {
                    // Next to other text it is a plain `*`.
                    out.push_str("[^/]*");
                    i += 1;
                }
            }
            '*' if !dot && starts_name => out.push_str(visible(next, glob)?),
            '*' => out.push_str("[^/]*"),
            '?' if !dot && starts_name => out.push_str("[^/.]"),
            '?' => out.push_str("[^/]"),
            '|' if chars[i.saturating_sub(1)] == '(' || next == Some(&')') => {
                return Err(glob.to_owned());
            }
            '|' if !groups.is_empty() => out.push('|'),
            // It separates two globs, but the second one has rules of its own.
            '|' => return Err(glob.to_owned()),
            ')' if groups.is_empty() => return Err(glob.to_owned()),
            '}' if braces.is_empty() => return Err(glob.to_owned()),
            ')' if !groups.is_empty() => {
                let (close, repeats) = groups.pop().unwrap();
                out.push_str(close);
                closed = out.len();
                // JavaScript does not allow a second `+` there, so nothing would match.
                if !repeats && chars.get(i + 1) == Some(&'+') && chars.get(i + 2) != Some(&'(') {
                    return Err(glob.to_owned());
                }
            }
            '{' => {
                out.push_str("(?:");
                braces.push(false);
            }
            '}' if !braces.is_empty() => {
                // `{a}` means these characters, and `{1..3}` a range.
                if braces.pop() == Some(false) {
                    return Err(glob.to_owned());
                }
                out.push(')');
                closed = out.len();
            }
            ',' if !braces.is_empty() => {
                *braces.last_mut().unwrap() = true;
                out.push('|');
            }
            '[' if next == Some(&'[') => return Err(glob.to_owned()),
            '[' => {
                let end = chars[i..].iter().position(|&c| c == ']').map(|n| n + i);
                let Some(end) = end else {
                    return Err(glob.to_owned());
                };
                let class: String = chars[i + 1..end].iter().collect();
                let plain = !class.contains(|c: char| "-*+?.^${}(|)[]!\\".contains(c));
                match class.strip_prefix(['!', '^']) {
                    Some("") => return Err(glob.to_owned()),
                    Some(_) if !dot && starts_name => return Err(glob.to_owned()),
                    Some(rest) => out.push_str(&format!("[^/{rest}]")),
                    // It also means these characters, for folders such as `[id]`.
                    None if plain => out.push_str(&format!(r"(?:\[{class}\]|[{class}])")),
                    None => out.push_str(&format!("[{class}]")),
                }
                closed = out.len();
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
    if !groups.is_empty() || !braces.is_empty() {
        return Err(glob.to_owned());
    }
    // Also the path as it is written, for folders such as `(group)` and `[id]`.
    Ok(format!("^(?:{out}|{})$", regex::escape(glob)))
}

/// A star at the start of a name that is not hidden. What comes after it must not add the dot.
fn visible(next: Option<&char>, glob: &str) -> Result<&'static str, String> {
    match next {
        Some('.') => Ok("[^/.][^/]*"),
        Some('?' | '*' | '+' | '@' | '!' | '(' | '[' | '{' | '\\') => Err(glob.to_owned()),
        _ => Ok("(?:[^/.][^/]*)?"),
    }
}

/// The glob as seen from `dir`: without `./`, a final `/`, or the way to `dir` itself.
fn from_dir(dir: &Path, glob: &str) -> String {
    let dir = slashes(dir);
    let absolute = if cfg!(windows) {
        glob.get(1..3) == Some(":/")
    } else {
        glob.starts_with('/')
    };
    let full = if absolute {
        glob.to_owned()
    } else {
        format!("{dir}/{glob}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            _ => parts.push(part),
        }
    }
    let base: Vec<_> = dir.split('/').filter(|part| !part.is_empty()).collect();
    let same = parts.iter().zip(&base).take_while(|(a, b)| a == b).count();
    let mut out = vec![".."; base.len() - same];
    out.extend(&parts[same..]);
    out.join("/")
}

/// How many folders up a path or glob starts.
fn ups(path: &str) -> usize {
    path.split('/').take_while(|part| *part == "..").count()
}

/// Globs that all start at the same folder.
struct Globs {
    set: RegexSet,
    ups: Vec<usize>,
}

impl Globs {
    /// `Err` holds a glob that is not supported.
    fn new(globs: &[String]) -> Result<Self, String> {
        let patterns = globs
            .iter()
            .map(|glob| to_regex(glob, true))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            set: RegexSet::new(patterns).map_err(|_| globs.join(", "))?,
            ups: globs.iter().map(|glob| ups(glob)).collect(),
        })
    }

    /// A wildcard never stands for `..`, so only a glob that goes up can match outside.
    fn is_match(&self, path: &str) -> bool {
        match ups(path) {
            0 => self.set.is_match(path),
            up => self.set.matches(path).iter().any(|it| self.ups[it] == up),
        }
    }
}

pub struct Matcher {
    dir: PathBuf,
    include: Globs,
    exclude: Globs,
    sources: Globs,
    /// Where the files outside `dir` can be.
    outside: Vec<PathBuf>,
}

impl Matcher {
    /// The globs start at `dir`. Files of `sources` count when they have tests of their own.
    /// `Err` holds a glob that is not supported.
    pub fn new(
        dir: &Path,
        include: &[String],
        exclude: &[String],
        sources: &[String],
    ) -> Result<Self, String> {
        let [include, exclude, sources] = [include, exclude, sources].map(|globs| {
            globs
                .iter()
                .map(|glob| from_dir(dir, glob))
                .collect::<Vec<_>>()
        });
        // Here, and only here, two stars in front of an ending enter folders.
        let exclude: Vec<_> = exclude
            .into_iter()
            .map(|glob| match glob.strip_prefix("**.") {
                Some(end) if end.chars().all(|c| c == '.' || c.is_ascii_alphanumeric()) => {
                    format!("**/*.{end}")
                }
                _ => glob,
            })
            .collect();
        let outside = include
            .iter()
            .chain(&sources)
            .filter(|glob| ups(glob) > 0)
            .map(|glob| {
                let folders = glob.rsplit_once('/').map_or("", |(folders, _)| folders);
                let plain: Vec<_> = folders
                    .split('/')
                    .take_while(|part| !part.contains(|c| "*?[]{}()!+@\\".contains(c)))
                    .collect();
                join(dir, &plain.join("/"))
            })
            .collect();
        Ok(Self {
            dir: dir.to_owned(),
            include: Globs::new(&include)?,
            exclude: Globs::new(&exclude)?,
            sources: Globs::new(&sources)?,
            outside,
        })
    }

    /// Whether `file` holds tests.
    pub fn has_tests(&self, file: &Path) -> bool {
        let path = relative(&self.dir, file);
        self.is_test(&path)
            || (self.sources.is_match(&path)
                && !self.exclude.is_match(&path)
                && crate::read_code(file).is_ok_and(|text| text.contains("import.meta.vitest")))
    }

    /// `path` is relative to the project folder, with `/`.
    pub fn is_test(&self, path: &str) -> bool {
        self.include.is_match(path) && !self.exclude.is_match(path)
    }

    fn skips_folder(&self, path: &str) -> bool {
        self.exclude.is_match(path)
    }

    /// Every file with tests.
    pub fn find_all(self: &Arc<Self>) -> Vec<PathBuf> {
        let mut walk = WalkBuilder::new(&self.dir);
        for folder in &self.outside {
            walk.add(folder);
        }
        self.find(walk)
    }

    /// The files with tests below `folder`.
    pub fn find_below(self: &Arc<Self>, folder: &Path) -> Vec<PathBuf> {
        self.find(WalkBuilder::new(folder))
    }

    fn find(self: &Arc<Self>, mut walk: WalkBuilder) -> Vec<PathBuf> {
        let (sender, found) = std::sync::mpsc::channel();
        let matcher = self.clone();
        let walk = walk
            .standard_filters(false)
            .follow_links(true)
            .filter_entry(move |entry| {
                entry.depth() == 0
                    || !entry.file_type().is_some_and(|kind| kind.is_dir())
                    || !matcher.skips_folder(&relative(&matcher.dir, entry.path()))
            })
            .build_parallel();
        walk.run(|| {
            let sender = sender.clone();
            Box::new(move |entry| {
                if let Ok(entry) = entry
                    && entry.file_type().is_some_and(|kind| !kind.is_dir())
                    && self.has_tests(entry.path())
                {
                    let _ = sender.send(entry.into_path());
                }
                WalkState::Continue
            })
        });
        drop(sender);
        let mut files: Vec<_> = found.into_iter().collect();
        files.sort();
        // A folder outside can hold `dir` too.
        files.dedup();
        files
    }
}

impl Matcher {
    /// Every folder that can hold code, without what the config excludes.
    pub fn folders(self: &Arc<Self>, root: &Path) -> Vec<PathBuf> {
        let matcher = self.clone();
        WalkBuilder::new(root)
            .standard_filters(false)
            .filter_entry(move |entry| {
                let name = entry.file_name().to_string_lossy();
                entry.depth() == 0
                    || (entry.file_type().is_some_and(|kind| kind.is_dir())
                        && !matches!(name.as_ref(), "node_modules" | ".git" | ".next" | "target")
                        && !matcher.skips_folder(&relative(&matcher.dir, entry.path())))
            })
            .build()
            .flatten()
            .map(ignore::DirEntry::into_path)
            .collect()
    }
}

/// The opposite of `relative`: no `..` stays in the path.
pub fn join(mut base: &Path, mut path: &str) -> PathBuf {
    // Only the whole name goes up. A folder can be called `..a`.
    while let Some(rest) = path.strip_prefix("..")
        && (rest.is_empty() || rest.starts_with('/'))
    {
        base = base.parent().unwrap_or(base);
        path = rest.trim_start_matches('/');
    }
    base.join(path)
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
        Matcher::new(Path::new(""), &[glob.to_owned()], &[], &[])
            .unwrap()
            .is_test(path)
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

    /// Each refusal starts Vitest, which is slow. These are what configs really say.
    #[test]
    fn usual_globs_are_accepted() {
        for glob in [
            r"**/*.{test,spec}.?(c|m)[jt]s?(x)",
            r"**/node_modules/**",
            r"**/.git/**",
            r"**/dist/**",
            r"src/**/*.test.ts",
            r"src/**/*.{test,spec}.{ts,tsx}",
            r"test/**/*.test.{js,mjs,cjs,ts,mts,cts,jsx,tsx}",
            r"tests/**/*.spec.ts",
            r"**/__tests__/**/*.[jt]s?(x)",
            r"**/?(*.)+(spec|test).[jt]s?(x)",
            r"packages/*/src/**/*.test.ts",
            r"packages/**/__tests__/**/*.spec.ts",
            r"**/*.test.ts",
            r"e2e/**",
            r"**/{karma,rollup,webpack,vite,vitest,jest,ava,babel,nyc,cypress,tsup,build,eslint,prettier}.config.*",
            r"**/*.d.ts",
            r"**/[.]**",
            r"**/virtual:*",
            r"app/routes/$id.test.ts",
            r"src/**/*.(test|spec).ts",
            r"./test/**/*.ts",
            r"**/cypress/**",
            r"**/.{idea,git,cache,output,temp}/**",
            r"**.test.ts",
            r"test/*.js",
            r"**/*",
            r"**/**/*.test.ts",
            r"src/**/**.ts",
            r"**/dist/**/**",
            r"src/**/*.{js,jsx,ts,tsx}",
        ] {
            assert!(to_regex(glob, true).is_ok(), "{glob}");
        }
    }

    #[test]
    fn a_plain_group_is_not_text() {
        let glob = "src/**/(*.)+(spec|test).+(ts|tsx|js)";
        for path in ["src/a.test.ts", "src/x/a.b.spec.tsx"] {
            assert!(matches(glob, path), "{path}");
        }
        assert!(!matches(glob, "src/test.ts"));
        assert!(matches("src/(a|b)/*.ts", "src/b/x.ts"));
        assert!(!matches("app/(group)/*.ts", "app/(group)/x.ts"));
        assert!(matches(r"app/\(group\)/*.ts", "app/(group)/x.ts"));
        assert!(matches("(a)+.ts", "aa.ts") && !matches("(a)+.ts", "a+.ts"));
        assert!(matches("(a)?.ts", ".ts") && !matches("(a)?.ts", "ab.ts"));
        assert!(matches("@(a|b)+.ts", "ab.ts") && matches("@(a|b)?.ts", ".ts"));
        assert!(matches("[a-c]+.ts", "ab.ts") && matches("a+.ts", "a+.ts"));
    }

    #[test]
    fn a_path_matches_itself() {
        for path in ["app/(group)/a.ts", "app/[id]/a.ts"] {
            assert!(matches(path, path), "{path}");
        }
        assert!(matches("app/[id]/**/*.ts", "app/[id]/x/a.ts"));
        assert!(matches("app/[id]/*.ts", "app/i/a.ts"));
        let matcher = Matcher::new(Path::new(""), &[], &["app/(group)".into()], &[]).unwrap();
        assert!(matcher.skips_folder("app/(group)"));
    }

    #[test]
    fn two_stars_next_to_text_stop_at_folders() {
        assert!(matches("src/**.test.ts", "src/a.test.ts"));
        assert!(!matches("src/**.test.ts", "src/x/a.test.ts"));
        assert!(matches("{src/**,lib/**}", "src/x/a.ts"));
        assert!(matches("{**/a.ts,b.ts}", "x/y/a.ts"));
        assert!(!matches("a[!b]c.ts", "a/c.ts"));
    }

    #[test]
    fn what_would_match_other_files_is_refused() {
        for glob in [
            "a{1..3}.ts",
            "{a}.ts",
            "[[:alpha:]].ts",
            "!(a).ts",
            "+(a)+.ts",
            "!a.ts",
            "(?:a).ts",
        ] {
            assert!(to_regex(glob, true).is_err(), "{glob}");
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
        let matcher = Matcher::new(
            Path::new(""),
            &[],
            &["**/node_modules/**".into(), "dist".into()],
            &[],
        )
        .unwrap();
        assert!(matcher.skips_folder("a/node_modules"));
        assert!(matcher.skips_folder("dist"));
        assert!(!matcher.skips_folder("src"));
    }

    #[test]
    fn globs_start_at_the_folder() {
        let dir = Path::new(if cfg!(windows) { "C:/a/app" } else { "/a/app" });
        let absolute = format!("{}/e2e/**", slashes(dir));
        for (glob, expected) in [
            ("./src//x/../*.ts", "src/*.ts"),
            ("e2e/", "e2e"),
            (absolute.as_str(), "e2e/**"),
            ("../shared/**", "../shared/**"),
            ("../app/src/**", "src/**"),
            (r"app/\(group\)/*.ts", r"app/\(group\)/*.ts"),
        ] {
            assert_eq!(from_dir(dir, glob), expected, "{glob}");
        }
    }

    #[test]
    fn a_wildcard_does_not_leave_the_folder() {
        assert!(!matches("**/*.ts", "../a.ts"));
        let dir = Path::new("/a/app");
        let globs = ["**/*.ts", "../shared/**/*.ts"].map(String::from);
        let matcher = Matcher::new(dir, &globs, &[], &[]).unwrap();
        assert!(matcher.is_test("a.ts") && matcher.is_test("../shared/x/a.ts"));
        assert!(!matcher.is_test("../other/a.ts") && !matcher.is_test("../../a.ts"));
    }

    /// Windows has no files with these names.
    #[cfg(unix)]
    mod against_tinyglobby {
        use super::*;

        /// Two folders, because `a` cannot be a file and a folder.
        const TREES: [&[&str]; 2] = [
            &[
                "a",
                "b",
                "ab",
                "ba",
                "x",
                ".a",
                "a.ts",
                "b.ts",
                ".ts",
                ".a.ts",
                "a.test.ts",
                "(a)",
                "[ab]",
                "a+",
                "+a",
                "a b",
                "$",
                "^a",
                "~",
                "_",
                "-",
                "a-b",
                "!a",
                "test",
                "a,b",
                "{a,b}",
                "c",
                "abab",
            ],
            &[
                "a/b",
                "a/a",
                "b/a",
                "a/.a",
                ".a/a",
                "a/x/x",
                "a/x/a.ts",
                "x/a.ts",
                "x/b/a.ts",
                "a/x/b/a.ts",
                "ab/(a)/b",
                "x/[a]/a",
                "test/a",
                "x/a.test.ts",
                "test/x/b.test.ts",
                "c",
            ],
        ];

        #[derive(Clone, Copy, PartialEq, Debug, serde::Serialize)]
        enum As {
            Include,
            Exclude,
            /// `import.meta.glob`, which leaves out hidden files.
            Import,
        }

        /// The files that tinyglobby finds, which looks for them in Vitest and in Vite.
        fn tinyglobby(kind: As, folder: &Path, globs: &[String]) -> Vec<Vec<String>> {
            let script = "const { globSync } = require('node:module').createRequire(process.argv[1])('tinyglobby')
let text = ''
process.stdin.on('data', data => (text += data)).on('end', () => {
  const [kind, cwd, globs] = JSON.parse(text)
  const options = { cwd, dot: kind !== 'Import', expandDirectories: false }
  const find = glob => (kind === 'Exclude' ? globSync('**/*', { ...options, ignore: [glob] }) : globSync([glob], options))
  console.log(JSON.stringify(globs.map(glob => find(glob).sort())))
})";
            let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/x.js");
            let mut node = std::process::Command::new("node")
                .args(["-e", script, fixtures])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let input = node.stdin.take().unwrap();
            serde_json::to_writer(input, &(kind, folder, globs)).unwrap();
            let output = node.wait_with_output().unwrap();
            serde_json::from_slice(&output.stdout).unwrap()
        }

        /// `None` is fine, because then Vitest runs the tests. Another answer is not.
        fn milon(kind: As, folder: &Path, paths: &[&str], glob: &str) -> Option<Vec<String>> {
            let one = [glob.to_owned()];
            let mut found: Vec<_> = match kind {
                As::Import => {
                    let regex = to_regex(&from_dir(Path::new(""), glob), false).ok()?;
                    let regex = regex::Regex::new(&regex).ok()?;
                    let paths = paths.iter().filter(|path| regex.is_match(path));
                    paths.map(|path| (*path).to_owned()).collect()
                }
                _ => {
                    let all = ["**/*".to_owned()];
                    let (include, exclude): (&[_], &[_]) = match kind {
                        As::Exclude => (&all, &one),
                        _ => (&one, &[]),
                    };
                    let matcher = Arc::new(Matcher::new(folder, include, exclude, &[]).ok()?);
                    let files = matcher.find_all().into_iter();
                    files.map(|file| relative(folder, &file)).collect()
                }
            };
            found.sort();
            Some(found)
        }

        fn compare(kind: As) {
            use proptest::{prelude::*, strategy::ValueTree, test_runner::TestRunner};
            let part = prop::sample::select(vec![
                "a", "b", "x", ".", "-", "/", "/", "*", "**", "**/", "/**", "?", "(", ")", "|",
                "{", "}", ",", "[", "]", "!", "+", "@(", "*(", "+(", "?(", "[ab]", "{a,b}", "[!a]",
                "[a-c]", ".ts", "test", "(a|b)", "_", "$", "^", "~", " ", r"\(",
            ]);
            let glob = prop::collection::vec(part, 1..7)
                .prop_map(|it| it.concat().trim_start_matches('/').to_owned());
            let count = std::env::var("CASES").map_or(400, |it| it.parse().unwrap());
            let mut runner = TestRunner::deterministic();
            let mut wrong = vec![];
            for (index, paths) in TREES.iter().enumerate() {
                let name = format!("milon-globs-{}-{kind:?}-{index}", std::process::id());
                let folder = std::env::temp_dir().join(name);
                for path in *paths {
                    let file = folder.join(path);
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(file, "").unwrap();
                }
                let folder = crate::real_path(&folder).unwrap();
                let (mut globs, mut ours) = (vec![], vec![]);
                while globs.len() < count {
                    let glob = glob.new_tree(&mut runner).unwrap().current();
                    // A glob that goes up finds other folders of this computer. Nobody writes the
                    // others, and `from_dir` makes them shorter in another way.
                    let short = from_dir(Path::new(""), &glob);
                    if short.is_empty() || glob.contains("..") || glob.contains("//") {
                        continue;
                    }
                    if let Some(found) = milon(kind, &folder, paths, &glob) {
                        ours.push(found);
                        globs.push(glob);
                    }
                }
                let theirs = tinyglobby(kind, &folder, &globs);
                std::fs::remove_dir_all(&folder).unwrap();
                for ((glob, ours), theirs) in globs.iter().zip(ours).zip(theirs) {
                    let only = |a: &[String], b: &[String]| -> Vec<_> {
                        a.iter().filter(|it| !b.contains(it)).cloned().collect()
                    };
                    if ours != theirs {
                        let (more, less) = (only(&ours, &theirs), only(&theirs, &ours));
                        wrong.push(format!("{glob:?} only milon {more:?} only Vitest {less:?}"));
                    }
                }
            }
            wrong.sort_by_key(|it| (it.len(), it.clone()));
            wrong.dedup();
            assert!(
                wrong.is_empty(),
                "{kind:?} {} of {count}\n{}",
                wrong.len(),
                wrong[..wrong.len().min(60)].join("\n")
            );
        }

        #[test]
        fn a_glob_finds_what_vitest_finds() {
            compare(As::Include);
        }

        #[test]
        fn a_glob_excludes_what_vitest_excludes() {
            compare(As::Exclude);
        }

        #[test]
        fn a_glob_imports_what_vite_imports() {
            compare(As::Import);
        }
    }

    #[test]
    fn relative_paths_can_leave_the_base() {
        assert_eq!(relative(Path::new("/a/b"), Path::new("/a/c/d")), "../c/d");
    }

    fn folders() -> impl proptest::strategy::Strategy<Value = PathBuf> {
        use proptest::prelude::*;
        let name = prop::sample::select(vec!["a", "b", "..a", "a b", ".b", "é", "[id]"]);
        let start = if cfg!(windows) { "C:/" } else { "/" };
        prop::collection::vec(name, 0..5)
            .prop_map(move |parts| PathBuf::from(start.to_owned() + &parts.join("/")))
    }

    proptest::proptest! {
        #[test]
        fn join_is_the_way_back_from_relative(base in folders(), path in folders()) {
            let back = join(&base, &relative(&base, &path));
            proptest::prop_assert_eq!(back.components().collect::<PathBuf>(), path.components().collect::<PathBuf>());
        }

        #[test]
        fn a_glob_seen_from_a_folder_stays_the_same_the_second_time(
            dir in folders(),
            parts in proptest::collection::vec(proptest::sample::select(vec!["a", "*", "**", "..", ".", "", "{a,b}"]), 1..6),
        ) {
            let once = from_dir(&dir, &parts.join("/"));
            proptest::prop_assert_eq!(from_dir(&dir, &once), once);
        }

        #[test]
        fn no_text_is_a_glob_that_panics(glob in proptest::collection::vec(proptest::prelude::any::<char>(), 0..10)) {
            let glob = String::from_iter(glob);
            let one = [glob];
            let _ = Matcher::new(Path::new("/a"), &one, &one, &[]);
        }
    }
}
