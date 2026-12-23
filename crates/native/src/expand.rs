//! `import.meta.glob` and `import()` with a path built from a template, which Vite turns
//! into lists of files. The text is rewritten before anything else reads it, without moving
//! lines, so stack traces still point at what the user wrote.

use std::path::Path;

use ignore::WalkBuilder;
use oxc::{
    allocator::Allocator,
    ast::ast::*,
    ast_visit::{Visit, walk},
    parser::Parser,
    span::{SourceType, Span},
};
use regex::Regex;

use crate::{
    glob::{self, slashes},
    transform::{self, Error},
};

/// What the file needs to know about its place in the project.
pub struct Files<'a> {
    /// The project's folder, with `/`.
    pub root: &'a str,
    /// The file being compiled, as the module id, which can end in a query.
    pub id: &'a str,
    pub alias: &'a dyn Fn(&str) -> Option<String>,
    pub tsconfig_paths: bool,
}

/// Where a call is, or an `import()` and its template. The text there is read again, so no
/// part of the tree has to outlive the visit.
enum Found {
    Glob(Span),
    Template(Span, Span),
}

/// `None` when there is nothing to rewrite.
pub fn expand(text: &str, kind: SourceType, files: &Files<'_>) -> Result<Option<String>, Error> {
    let globs = text.contains("import.meta.glob");
    if !globs && !(text.contains("import(") && text.contains('`')) {
        return Ok(None);
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, kind).parse();
    if !parsed.diagnostics.is_empty() {
        // The compiler reports it.
        return Ok(None);
    }
    let mut calls = Calls(Vec::new());
    calls.visit_program(&parsed.program);

    let mut edits: Vec<(Span, String)> = Vec::new();
    let mut imports = Vec::new();
    let mut index = 0;
    for found in calls.0 {
        let (span, code) = match found {
            Found::Glob(span) => {
                let expression = reread(&allocator, text, span, kind)?;
                let Expression::CallExpression(call) = &expression else {
                    return Err(Error::Unsupported("this import.meta.glob".into()));
                };
                if call.optional {
                    return Err(Error::Unsupported("import.meta.glob?.()".into()));
                }
                let (patterns, options) =
                    arguments(call).map_err(|failed| failed.at(text, span))?;
                let before = text[..span.start as usize].trim_end();
                let keys = before.ends_with("Object.keys(");
                let code = generate(files, &patterns, &options, index, keys, &mut imports)
                    .map_err(|failed| failed.at(text, span))?;
                index += 1;
                (span, code)
            }
            Found::Template(span, inner) => {
                let source = &text[span.start as usize..span.end as usize];
                let dependency = files.id.contains("/node_modules/");
                if dependency || source.contains("@vite-ignore") {
                    continue;
                }
                let expression = reread(&allocator, text, inner, kind)?;
                let Expression::TemplateLiteral(template) = &expression else {
                    continue;
                };
                let written = &text[inner.start as usize + 1..inner.end as usize - 1];
                let Some(code) = dynamic(written, files, template, index, &mut imports)
                    .map_err(|failed| failed.at(text, span))?
                else {
                    continue;
                };
                index += 1;
                (span, code)
            }
        };
        if edits.last().is_some_and(|(last, _)| span.start < last.end) {
            return Err(Error::Unsupported("a glob inside another one".into()));
        }
        edits.push((span, code));
    }
    if edits.is_empty() {
        return Ok(None);
    }

    // Vite puts the eager imports first, on the first line so nothing moves.
    let start = if text.starts_with("#!") {
        text.find('\n').map_or(text.len(), |at| at + 1)
    } else if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let mut out = String::with_capacity(text.len() * 2);
    out.push_str(&text[..start]);
    for import in imports {
        out.push_str(&import);
        out.push(';');
    }
    let mut last = start;
    for (span, mut code) in edits {
        let (from, to) = (span.start as usize, span.end as usize);
        let lines = |text: &str| text.matches('\n').count();
        let missing = lines(&text[from..to]).saturating_sub(lines(&code));
        // Before the closing bracket, where a line break changes nothing.
        code.insert_str(code.len() - 1, &"\n".repeat(missing));
        out.push_str(&text[last..from]);
        out.push_str(&code);
        last = to;
    }
    out.push_str(&text[last..]);
    Ok(Some(out))
}

/// Parses one expression of a file that already parsed as a whole.
fn reread<'a>(
    allocator: &'a Allocator,
    text: &'a str,
    span: Span,
    kind: SourceType,
) -> Result<Expression<'a>, Error> {
    Parser::new(
        allocator,
        &text[span.start as usize..span.end as usize],
        kind,
    )
    .parse_expression()
    .map_err(|_| Error::Unsupported("this glob".into()))
}

struct Calls(Vec<Found>);

impl<'a> Visit<'a> for Calls {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &call.callee
            && let Expression::ImportMeta(_) = member.object
            && member.property.name == "glob"
        {
            self.0.push(Found::Glob(call.span));
            return;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_import_expression(&mut self, import: &ImportExpression<'a>) {
        if let Expression::TemplateLiteral(template) = &import.source
            && !template.expressions.is_empty()
        {
            self.0.push(Found::Template(import.span, template.span));
            return;
        }
        walk::walk_import_expression(self, import);
    }
}

enum Failed {
    /// Vite's own error for this file.
    Invalid(String),
    Unsupported(String),
}

impl Failed {
    fn at(self, text: &str, span: Span) -> Error {
        match self {
            Self::Invalid(message) => transform::syntax_at(message, span.start as usize, text),
            Self::Unsupported(what) => Error::Unsupported(what),
        }
    }
}

fn invalid(message: impl std::fmt::Display) -> Failed {
    Failed::Invalid(format!("Invalid glob import syntax: {message}"))
}

#[derive(Default)]
struct Options {
    eager: bool,
    import: Option<String>,
    /// With its `?`.
    query: String,
    base: Option<String>,
    exhaustive: bool,
    ignore_case: bool,
}

fn literal(expression: &Expression) -> Option<String> {
    match expression {
        Expression::StringLiteral(it) => it.value.as_str().map(str::to_owned),
        Expression::TemplateLiteral(it) if it.expressions.is_empty() => {
            Some(it.quasis[0].value.raw.as_str().to_owned())
        }
        _ => None,
    }
}

fn arguments(call: &CallExpression) -> Result<(Vec<String>, Options), Failed> {
    let count = call.arguments.len();
    if !(1..=2).contains(&count) {
        return Err(invalid(format!("Expected 1-2 arguments, but got {count}")));
    }
    let pattern = |expression: Option<&Expression>| {
        expression
            .map(Expression::get_inner_expression)
            .and_then(literal)
            .ok_or_else(|| invalid("Could only use literals"))
    };
    let first = call.arguments[0]
        .as_expression()
        .map(Expression::get_inner_expression);
    let patterns = match first {
        Some(Expression::ArrayExpression(array)) => array
            .elements
            .iter()
            .filter(|element| !matches!(element, ArrayExpressionElement::Elision(_)))
            .map(|element| pattern(element.as_expression()))
            .collect::<Result<_, _>>()?,
        other => vec![pattern(other)?],
    };
    let mut options = Options::default();
    if let Some(second) = call.arguments.get(1) {
        let Some(Expression::ObjectExpression(object)) =
            second.as_expression().map(Expression::get_inner_expression)
        else {
            return Err(invalid(
                "Expected the second argument to be an object literal",
            ));
        };
        read_options(object, &mut options)?;
    }
    Ok((patterns, options))
}

fn properties<'b, 'a>(
    object: &'b ObjectExpression<'a>,
) -> Result<Vec<(String, &'b Expression<'a>)>, Failed> {
    object
        .properties
        .iter()
        .map(|property| {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return Err(not_static());
            };
            let name = property.key.static_name().ok_or_else(not_static)?;
            let name = name.as_str().ok_or_else(not_static)?.to_owned();
            Ok((name, property.value.get_inner_expression()))
        })
        .collect()
}

fn not_static() -> Failed {
    invalid("Vite is unable to parse the glob options as the value is not static")
}

/// A string, number or boolean, as JavaScript writes it, with its type.
fn value(expression: &Expression) -> Result<(String, &'static str), Failed> {
    if let Some(text) = literal(expression) {
        return Ok((text, "string"));
    }
    match expression {
        Expression::BooleanLiteral(it) => Ok((it.value.to_string(), "boolean")),
        Expression::NumericLiteral(it) => Ok((it.value.to_string(), "number")),
        Expression::ObjectExpression(_) => Ok((String::new(), "object")),
        Expression::Identifier(it) if it.name != "undefined" => Err(not_static()),
        _ => Err(Failed::Unsupported(
            "computed import.meta.glob options".into(),
        )),
    }
}

fn read_options(object: &ObjectExpression, options: &mut Options) -> Result<(), Failed> {
    let mut old_query = None;
    for (name, expression) in properties(object)? {
        let (text, kind) = value(expression)?;
        let expected: &[&str] = match name.as_str() {
            "as" | "import" | "base" => &["string"],
            "eager" | "exhaustive" | "caseSensitive" => &["boolean"],
            "query" => &["string", "object"],
            _ => return Err(invalid(format!("Unknown glob option \"{name}\""))),
        };
        if !expected.contains(&kind) {
            let expected = expected.join(" or ");
            return Err(invalid(format!(
                "Expected glob option \"{name}\" to be of type {expected}, but got {kind}"
            )));
        }
        match name.as_str() {
            "as" => old_query = Some(text),
            "import" => options.import = Some(text),
            "base" => options.base = Some(text).filter(|base| !base.is_empty()),
            "eager" => options.eager = text == "true",
            "exhaustive" => options.exhaustive = text == "true",
            "caseSensitive" => options.ignore_case = text == "false",
            _ => match expression {
                Expression::ObjectExpression(query) => {
                    let mut pairs = Vec::new();
                    for (key, expression) in properties(query)? {
                        let (text, kind) = value(expression)?;
                        if kind == "object" {
                            return Err(invalid(format!(
                                "Expected glob option \"query.{key}\" to be of type string, number, or boolean, but got object"
                            )));
                        }
                        let plain = |it: &str| {
                            it.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                        };
                        if !plain(&key) || !plain(&text) {
                            return Err(Failed::Unsupported(
                                "special characters in a glob query".into(),
                            ));
                        }
                        pairs.push(if text.is_empty() {
                            key
                        } else {
                            format!("{key}={text}")
                        });
                    }
                    options.query = pairs.join("&");
                }
                _ => options.query = text,
            },
        }
    }
    if let Some(base) = &options.base
        && !["/", "./", "../"].iter().any(|it| base.starts_with(it))
    {
        return Err(invalid(format!(
            "Option \"base\" must start with '/', './' or '../', but got \"{base}\""
        )));
    }
    if let Some(old) = old_query {
        if matches!(old.as_str(), "raw" | "url") {
            options.import.get_or_insert("default".into());
        }
        if !options.query.is_empty() {
            return Err(invalid(
                "Options \"as\" and \"query\" cannot be used together",
            ));
        }
        options.query = old;
    }
    if !options.query.is_empty() && !options.query.starts_with('?') {
        options.query.insert(0, '?');
    }
    Ok(())
}

/// Resolves `.` and `..` of `path` after the folder `from`.
fn join(from: &str, path: &str) -> String {
    let mut parts: Vec<&str> = from.trim_end_matches('/').split('/').collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > 1 => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// As a path a person would import: `./a` or `../a`.
fn from(folder: &str, file: &str) -> String {
    let path = glob::relative(Path::new(folder), Path::new(file));
    if path.starts_with("../") {
        path
    } else {
        format!("./{path}")
    }
}

/// One glob: the folder where the search starts, and what to match below it.
struct Pattern {
    folder: String,
    rest: String,
}

impl Pattern {
    fn new(folder: &str, glob: &str) -> Self {
        let mut parts: Vec<&str> = glob.split('/').filter(|part| *part != ".").collect();
        let fixed = parts[..parts.len().saturating_sub(1)]
            .iter()
            .take_while(|part| !part.contains(['*', '?', '[', '{', '\\']))
            .count();
        let rest = parts.split_off(fixed).join("/");
        Self {
            folder: join(folder, &parts.join("/")),
            rest,
        }
    }

    /// Matches paths below `folder`, or whole paths with `whole`.
    fn regex(&self, options: &Options, whole: bool) -> Result<Regex, Failed> {
        let unsupported = || Failed::Unsupported(format!("the glob \"{}\"", self.rest));
        let body = glob::to_regex(&self.rest, options.exhaustive).map_err(|_| unsupported())?;
        let folder = if whole {
            regex::escape(&format!("{}/", self.folder))
        } else {
            String::new()
        };
        let case = if options.ignore_case { "(?i)" } else { "" };
        Regex::new(&format!("{case}^{folder}{}", &body[1..])).map_err(|_| unsupported())
    }
}

/// The alias of the text, written the way Vite writes paths.
fn aliased(files: &Files, text: &str) -> Option<String> {
    let to = (files.alias)(text)?;
    let to = slashes(Path::new(&to));
    Some(to.strip_prefix("/@fs").unwrap_or(&to).to_owned())
}

/// The files that match, in Vite's order.
fn search(files: &Files, patterns: &[String], options: &Options) -> Result<Vec<String>, Failed> {
    let file = files.id.split('?').next().unwrap_or(files.id);
    let here = match &options.base {
        Some(base) if base.starts_with('/') => join(files.root, base),
        Some(base) => join(parent(file), base),
        None => parent(file).to_owned(),
    };
    let mut wanted = Vec::new();
    let mut unwanted = Vec::new();
    for pattern in patterns {
        let (negated, glob) = match pattern.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, pattern.as_str()),
        };
        if glob.contains(['(', ')']) {
            return Err(Failed::Unsupported("parentheses in a glob".into()));
        }
        let parsed = if let Some(rest) = glob.strip_prefix('/') {
            Pattern::new(files.root, rest)
        } else if glob.starts_with("./") || glob.starts_with("../") {
            Pattern::new(&here, glob)
        } else if glob.starts_with("**") {
            if !negated {
                return Err(Failed::Unsupported("a glob that starts with **".into()));
            }
            // Matched below the folder that all the other patterns share.
            unwanted.push((Pattern::new("", glob), false));
            continue;
        } else if let Some(to) = aliased(files, glob) {
            let to = to.as_str();
            let folder = if to.starts_with('/') { "" } else { &here };
            match to.split_once(':') {
                // A drive letter on Windows.
                Some((drive, rest)) if drive.len() == 1 => {
                    Pattern::new(&format!("{drive}:"), rest.trim_start_matches('/'))
                }
                _ => Pattern::new(folder, to),
            }
        } else if files.tsconfig_paths || glob.starts_with('#') {
            return Err(Failed::Unsupported(format!("the glob \"{glob}\"")));
        } else {
            return Err(Failed::Invalid(format!(
                "Invalid glob: \"{glob}\" (resolved: \"{glob}\"). It must start with '/' or './'"
            )));
        };
        if negated {
            let regex = parsed.regex(options, true)?;
            unwanted.push((
                Pattern {
                    folder: String::new(),
                    rest: regex.to_string(),
                },
                true,
            ));
        } else {
            wanted.push(parsed);
        }
    }

    // What `node_modules` is judged from, as Vite's `getCommonBase`.
    let mut common: Option<String> = None;
    for pattern in &wanted {
        let mut folder = pattern.folder.as_str();
        if folder
            .rsplit('/')
            .next()
            .is_some_and(|name| name.contains('.'))
        {
            folder = parent(folder);
        }
        common = Some(match common {
            None => folder.to_owned(),
            Some(common) => common
                .split('/')
                .zip(folder.split('/'))
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect::<Vec<_>>()
                .join("/"),
        });
    }
    let Some(common) = common else {
        return Ok(Vec::new());
    };
    let unwanted = unwanted
        .into_iter()
        .map(|(pattern, whole)| {
            Ok(if whole {
                (Regex::new(&pattern.rest).expect("made from a regex"), true)
            } else {
                (pattern.regex(options, false)?, false)
            })
        })
        .collect::<Result<Vec<_>, Failed>>()?;

    let mut found = Vec::new();
    for pattern in &wanted {
        let regex = pattern.regex(options, false)?;
        let rest = &pattern.rest;
        let hidden = options.exhaustive
            || ["/.", "{.", ",."].iter().any(|it| rest.contains(it))
            || rest.starts_with('.');
        let modules = options.exhaustive;
        let depth = (!rest.contains("**") && !rest.contains('{')).then(|| rest.split('/').count());
        let walk = WalkBuilder::new(&pattern.folder)
            .standard_filters(false)
            .follow_links(true)
            .max_depth(depth)
            .filter_entry(move |entry| {
                let name = entry.file_name().to_string_lossy();
                entry.depth() == 0
                    || !entry.file_type().is_some_and(|kind| kind.is_dir())
                    || ((modules || name != "node_modules") && (hidden || !name.starts_with('.')))
            })
            .build();
        for entry in walk.flatten() {
            if !entry.file_type().is_some_and(|kind| !kind.is_dir()) {
                continue;
            }
            let path = slashes(entry.path());
            let Some(below) = path
                .strip_prefix(&pattern.folder)
                .and_then(|it| it.strip_prefix('/'))
            else {
                continue;
            };
            let shared = path
                .strip_prefix(&common)
                .map_or(path.as_str(), |it| it.trim_start_matches('/'));
            if path != files.id
                && regex.is_match(below)
                && (modules || !format!("/{shared}").contains("/node_modules/"))
                && !unwanted
                    .iter()
                    .any(|(regex, whole)| regex.is_match(if *whole { &path } else { shared }))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// The object Vite puts in place of the call. Eager imports go to `imports`.
fn generate(
    files: &Files,
    patterns: &[String],
    options: &Options,
    index: usize,
    only_keys: bool,
    imports: &mut Vec<String>,
) -> Result<String, Failed> {
    let quote = |text: &str| serde_json::to_string(text).expect("text is always valid JSON");
    let file = files.id.split('?').next().unwrap_or(files.id);
    let folder = parent(file);
    let relative = patterns.iter().all(|it| it.starts_with(['.', '!']));
    let key = options.import.as_deref().filter(|key| *key != "*");
    let mut properties = Vec::new();
    for (number, found) in search(files, patterns, options)?.into_iter().enumerate() {
        let import = from(folder, &found);
        let shown = match &options.base {
            Some(base) if base.starts_with('/') => from(&join(files.root, base), &found),
            Some(base) => from(&join(folder, base), &found),
            None if relative => import.clone(),
            None => {
                let path = glob::relative(Path::new(files.root), Path::new(&found));
                if path.starts_with("../") {
                    path
                } else {
                    format!("/{path}")
                }
            }
        };
        let shown = quote(&shown);
        if only_keys {
            properties.push(format!("{shown}: 0"));
            continue;
        }
        let import = quote(&format!("{import}{}", options.query));
        if options.eager {
            let name = format!("__vite_glob_{index}_{number}");
            let what = match key {
                Some(key) => format!("{{ {key} as {name} }}"),
                None => format!("* as {name}"),
            };
            imports.push(format!("import {what} from {import}"));
            properties.push(format!("{shown}: {name}"));
        } else {
            let then = key.map_or(String::new(), |key| {
                format!(".then(m => m[{}])", quote(key))
            });
            properties.push(format!("{shown}: () => import({import}){then}"));
        }
    }
    let object = properties.join(",");
    Ok(if only_keys {
        format!("{{{object}}}")
    } else {
        format!("/* #__PURE__ */ Object.assign({{{object}}})")
    })
}

/// `*` for every part that is only known when the code runs. `None` where Vite gives up
/// with a warning and keeps the import.
fn to_glob(expression: &Expression) -> Option<String> {
    let text = |text: &str| {
        (!text.contains('*')).then(|| {
            let mut out = String::new();
            for c in text.chars() {
                if "?[]{}()!|\\".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        })
    };
    match expression.get_inner_expression() {
        Expression::TemplateLiteral(template) => {
            let mut out = String::new();
            for (at, quasi) in template.quasis.iter().enumerate() {
                out.push_str(&text(quasi.value.raw.as_str())?);
                if let Some(expression) = template.expressions.get(at) {
                    out.push_str(&to_glob(expression)?);
                }
            }
            Some(out)
        }
        Expression::BinaryExpression(it) => (it.operator == BinaryOperator::Addition)
            .then(|| Some(to_glob(&it.left)? + &to_glob(&it.right)?))?,
        Expression::CallExpression(call) => match &call.callee {
            Expression::StaticMemberExpression(member) if member.property.name == "concat" => {
                let mut out = to_glob(&member.object)?;
                for argument in &call.arguments {
                    out.push_str(&to_glob(argument.as_expression()?)?);
                }
                Some(out)
            }
            _ => Some("*".into()),
        },
        Expression::StringLiteral(it) => text(it.value.as_str()?),
        Expression::NumericLiteral(_) => None,
        _ => Some("*".into()),
    }
}

/// Where the query of an import starts, ignoring `?` inside `${}` and folder names.
fn split_query(path: &str) -> (&str, &str) {
    let from = path.rfind(['/', '|', '}']).map_or(0, |at| at + 1);
    path[from..]
        .find('?')
        .map_or((path, ""), |at| path.split_at(from + at))
}

/// Vite's `dynamic-import-vars`. `None` keeps the import as it is.
fn dynamic(
    written: &str,
    files: &Files,
    template: &TemplateLiteral,
    index: usize,
    imports: &mut Vec<String>,
) -> Result<Option<String>, Failed> {
    let file = files.id.split('?').next().unwrap_or(files.id);
    let folder = parent(file);

    let mut glob = String::new();
    for (at, quasi) in template.quasis.iter().enumerate() {
        let quasi = quasi.value.raw.as_str();
        if quasi.contains('*') {
            return Ok(None);
        }
        for c in quasi.chars() {
            if "[]{}()!|\\".contains(c) {
                glob.push('\\');
            }
            glob.push(c);
        }
        if let Some(expression) = template.expressions.get(at) {
            let Some(part) = to_glob(expression) else {
                return Ok(None);
            };
            glob.push_str(&part);
        }
    }
    let mut written = written.to_owned();
    // Aliases work here too.
    if !glob.starts_with(['.', '/']) {
        let (Some(to), Some(pattern)) = (aliased(files, &written), aliased(files, &glob)) else {
            return Ok(None);
        };
        written = from(folder, &to);
        glob = from(folder, &pattern);
    }
    while glob.contains("**") {
        glob = glob.replace("**", "*");
    }
    let (pattern, _) = split_query(&glob);
    let (raw, query) = split_query(&written);
    // The same checks, where Vite warns and leaves the import.
    let own_folder = pattern
        .strip_prefix("./*.")
        .is_some_and(|rest| rest.chars().all(|c| c.is_alphanumeric() || c == '_'));
    let name = pattern.rsplit('/').next().unwrap_or("");
    if !pattern.contains('*')
        || !(pattern.starts_with("./") || pattern.starts_with("../"))
        || own_folder
        || name.rfind('.').is_none_or(|at| at == 0)
    {
        return Ok(None);
    }
    let options = Options {
        query: query.to_owned(),
        import: query
            .split(['?', '&'])
            .any(|it| matches!(it, "worker" | "sharedworker" | "url" | "raw"))
            .then(|| "*".into()),
        ..Options::default()
    };
    let object = generate(
        files,
        &[pattern.to_owned()],
        &options,
        index,
        false,
        imports,
    )?;
    let raw = from(folder, &join(folder, raw));
    let depth = raw.split('/').count();
    Ok(Some(format!(
        "((g, p, s) => {{ const v = g[p]; if (v) return typeof v === 'function' ? v() : Promise.resolve(v); return new Promise((_, reject) => {{ (typeof queueMicrotask === 'function' ? queueMicrotask : setTimeout)(reject.bind(null, new Error('Unknown variable dynamic import: ' + p + (p.split('/').length !== s ? '. Note that variables only represent file names one level deep.' : '')))) }}) }})({object}, `{raw}`, {depth})"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(text: &str) -> Result<Option<String>, Error> {
        let files = Files {
            root: "/nowhere",
            id: "/nowhere/a.test.ts",
            alias: &|_| None,
            tsconfig_paths: false,
        };
        expand(text, SourceType::ts(), &files)
    }

    #[test]
    fn lines_do_not_move() {
        let text = "const a = import.meta.glob([\n  './x/*.ts',\n], {\n  eager: true,\n})\nfail()";
        let out = rewrite(text).unwrap().unwrap();
        assert_eq!(
            out.matches('\n').count(),
            text.matches('\n').count(),
            "{out}"
        );
    }

    #[test]
    fn only_literals_make_a_glob() {
        let error = rewrite("const p = './*'\nimport.meta.glob(p)").unwrap_err();
        assert!(matches!(error, Error::Syntax { line: 2, .. }), "{error:?}");
    }

    #[test]
    fn what_vite_cannot_list_stays() {
        for text in [
            "import(`${a}.ts`)",
            "import(`./${a}.ts`)",
            "import(`./pages/${a}`)",
            "import(`some-package/${a}.js`)",
            "import(/* @vite-ignore */ `./pages/${a}.ts`)",
        ] {
            assert_eq!(rewrite(text), Ok(None), "{text}");
        }
    }

    #[test]
    fn queries_start_after_the_names() {
        assert_eq!(
            split_query("./a/${x?.y}.ts?raw"),
            ("./a/${x?.y}.ts", "?raw")
        );
        assert_eq!(split_query("./a?/b.ts"), ("./a?/b.ts", ""));
    }
}
