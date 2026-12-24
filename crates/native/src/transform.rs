//! Turns one file into code the workers can run.
//!
//! The project's own files become what Vite's module runner expects, because Vitest's
//! worker runs them. Packages become plain functions that our loader runs, see `worker.mjs`.

use std::path::Path;

use oxc::{
    allocator::{Allocator, ArenaVec, GetAllocator, TakeIn},
    ast::{ast::*, builder::AstBuilder},
    ast_visit::{Visit, VisitMut, walk, walk_mut},
    codegen::{Codegen, CodegenOptions},
    diagnostics::OxcDiagnostic,
    parser::Parser,
    semantic::{ScopeFlags, SemanticBuilder},
    span::{GetSpan, SPAN, SourceType, Span},
    transformer::{HelperLoaderMode, JsxRuntime, TransformOptions, Transformer},
};
use oxc_resolver::CompilerOptions;
use oxc_sourcemap::SourceMap;
use oxc_transformer_plugins::ModuleRunnerTransform;
use serde::{Deserialize, Serialize};

use crate::{config::Jsx, expand};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Import,
    /// `import()`, which can wait.
    Dynamic,
    Require,
}

/// The project's own code, for Vite's module runner.
#[derive(Debug, Default)]
pub struct Source {
    pub code: String,
    pub map: String,
    /// Paths given to `vi.mock`, `vi.importActual` and similar, as written.
    pub mocks: Vec<String>,
    /// Which files it loads depends on which files exist.
    pub globbed: bool,
}

/// Code from a package.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Package {
    /// A function with the CommonJS arguments.
    Cjs(String),
    /// A function with the module runner arguments that runs without waiting.
    Esm(String),
    /// Has a top-level `await`, so Node itself must load it.
    Native,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    /// The user's mistake, shown as the error of the file.
    Syntax {
        message: String,
        line: u32,
        column: u32,
    },
    /// Valid code that only Vite can compile.
    Unsupported,
}

/// `resolve` returns what to import instead, or `None` to keep the text.
pub fn source(
    path: &Path,
    text: &str,
    jsx: &Jsx,
    typescript: Option<&CompilerOptions>,
    files: &expand::Files<'_>,
    mut resolve: impl FnMut(&str) -> Option<String>,
) -> Result<Source, Error> {
    let allocator = Allocator::default();
    let kind = SourceType::from_path(path)
        .unwrap_or_default()
        .with_module(true);
    // Vite reads JSX in .js files only with a plugin, but React projects expect it to work.
    let kind = if kind.is_javascript() {
        kind.with_jsx(true)
    } else {
        kind
    };
    let expanded = expand::expand(text, kind, files)?;
    let globbed = expanded.is_some();
    let text = expanded.as_deref().unwrap_or(text);
    let parsed = Parser::new(&allocator, text, kind).parse();
    let mut program = parsed.program;
    if let Some(error) = parsed.diagnostics.into_iter().next() {
        return Err(syntax(&error, text));
    }

    let scoping = SemanticBuilder::new()
        .with_excess_capacity(2.0)
        .with_enum_eval(true)
        .build(&program)
        .semantic
        .into_scoping();
    let options = options(jsx, typescript);
    let transformed =
        Transformer::new(&allocator, path, &options).build_with_scoping(scoping, &mut program);
    if let Some(error) = transformed.diagnostics.into_iter().next() {
        return Err(syntax(&error, text));
    }

    let ast = AstBuilder::from_program(&allocator, &program);
    let mut mocks = Mocks::default();
    mocks.visit_program(&program);
    Specifiers {
        ast: &ast,
        resolve: &mut resolve,
    }
    .visit_program(&mut program);

    let scoping = SemanticBuilder::new()
        .build(&program)
        .semantic
        .into_scoping();
    keep_export_comments(&program);
    ModuleRunnerTransform::new().transform(&allocator, &mut program, scoping);
    protect_exports(&mut program, &ast);
    Imported.visit_program(&mut program);
    if text.contains("mock") || text.contains("hoisted") {
        hoist_mocks(&mut program, &allocator, &ast)?;
    }

    let output = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(path.to_owned()),
            ..CodegenOptions::default()
        })
        .build(&program);
    Ok(Source {
        code: output.code,
        map: output
            .map
            .map(|map| map.to_json_string())
            .unwrap_or_default(),
        mocks: mocks.0,
        globbed,
    })
}

fn syntax(error: &OxcDiagnostic, text: &str) -> Error {
    let offset = error
        .labels
        .first()
        .map_or(0, |label| label.offset() as usize);
    syntax_at(error.message.to_string(), offset, text)
}

/// The user's mistake at a byte of the text.
pub fn syntax_at(message: String, offset: usize, text: &str) -> Error {
    let before = text.get(..offset).unwrap_or("");
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    Error::Syntax {
        message,
        line: before.matches('\n').count() as u32 + 1,
        column: before[line_start..].encode_utf16().count() as u32 + 1,
    }
}

fn options(jsx: &Jsx, typescript: Option<&CompilerOptions>) -> TransformOptions {
    let mut options = TransformOptions::default();
    options.helper_loader.mode = HelperLoaderMode::External;
    options.jsx.development = true;
    options.jsx.jsx_plugin = true;
    options.jsx.import_source = jsx.import_source.clone();
    options.jsx.pragma = jsx.pragma.clone();
    options.jsx.pragma_frag = jsx.pragma_frag.clone();
    let mut runtime = jsx.runtime.clone();
    if let Some(ts) = typescript {
        // These win only when the Vite config says nothing, as in Vite.
        if runtime.is_none() {
            runtime = match ts.jsx.as_deref() {
                Some("react") => Some("classic".into()),
                Some("react-jsx" | "react-jsxdev") => Some("automatic".into()),
                _ => None,
            };
        }
        if options.jsx.import_source.is_none() {
            options.jsx.import_source = ts.jsx_import_source.clone();
        }
        if options.jsx.pragma.is_none() {
            options.jsx.pragma = ts.jsx_factory.clone();
        }
        if options.jsx.pragma_frag.is_none() {
            options.jsx.pragma_frag = ts.jsx_fragment_factory.clone();
        }
        options.typescript.only_remove_type_imports = ts.verbatim_module_syntax == Some(true);
        options.decorator.legacy = ts.experimental_decorators == Some(true);
        options.decorator.emit_decorator_metadata = ts.emit_decorator_metadata == Some(true);
        let modern_target = ts.target.as_deref().is_none_or(|target| {
            let target = target.to_ascii_lowercase();
            target == "esnext"
                || target
                    .trim_start_matches("es")
                    .parse::<u32>()
                    .is_ok_and(|year| year >= 2022)
        });
        if !ts.use_define_for_class_fields.unwrap_or(modern_target) {
            options.assumptions.set_public_class_fields = true;
            options.typescript.remove_class_fields_without_initializer = true;
        }
    }
    if runtime.as_ref().unwrap_or(&jsx.default_runtime) == "classic" {
        options.jsx.runtime = JsxRuntime::Classic;
    } else {
        // The automatic runtime rejects them.
        options.jsx.pragma = None;
        options.jsx.pragma_frag = None;
    }
    options
}

const MOCK_CALLS: [&str; 6] = [
    "mock",
    "unmock",
    "doMock",
    "doUnmock",
    "importActual",
    "importMock",
];

#[derive(Default)]
struct Mocks(Vec<String>);

impl<'a> Visit<'a> for Mocks {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &call.callee
            && MOCK_CALLS.contains(&member.property.name.as_str())
            && let Some(Argument::StringLiteral(path)) = call.arguments.first()
            && let Some(path) = path.value.as_str()
        {
            self.0.push(path.to_owned());
        }
        walk::walk_call_expression(self, call);
    }
}

struct Specifiers<'b, 'a, F> {
    ast: &'b AstBuilder<'a>,
    resolve: &'b mut F,
}

impl<'a, F: FnMut(&str) -> Option<String>> Specifiers<'_, 'a, F> {
    fn replace(&mut self, literal: &mut StringLiteral<'a>) {
        if let Some(to) = literal.value.as_str().and_then(|text| (self.resolve)(text)) {
            literal.value = self.ast.allocator().alloc_str(&to).into();
            literal.raw = None;
        }
    }
}

impl<'a, F: FnMut(&str) -> Option<String>> VisitMut<'a> for Specifiers<'_, 'a, F> {
    fn visit_import_declaration(&mut self, it: &mut ImportDeclaration<'a>) {
        self.replace(&mut it.source);
    }

    fn visit_export_all_declaration(&mut self, it: &mut ExportAllDeclaration<'a>) {
        self.replace(&mut it.source);
    }

    fn visit_export_from_declaration(&mut self, it: &mut ExportFromDeclaration<'a>) {
        self.replace(&mut it.source);
    }

    fn visit_import_expression(&mut self, it: &mut ImportExpression<'a>) {
        if let Expression::StringLiteral(source) = &mut it.source {
            self.replace(source);
        }
        walk_mut::walk_import_expression(self, it);
    }
}

/// The call in `vi.mock()`, `await vi.hoisted()` and the like, when `expression` is one.
fn vi_call<'b, 'a>(
    expression: &'b Expression<'a>,
    names: &[&str],
) -> Option<&'b CallExpression<'a>> {
    let call = match expression {
        Expression::AwaitExpression(wait) => return vi_call(&wait.argument, names),
        Expression::CallExpression(call) => call,
        _ => return None,
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let object = match &member.object {
        Expression::Identifier(object) => object.name.as_str(),
        Expression::StaticMemberExpression(object) => object.property.name.as_str(),
        _ => return None,
    };
    (matches!(object, "vi" | "vitest") && names.contains(&member.property.name.as_str()))
        .then_some(call)
}

const HOISTED: [&str; 3] = ["mock", "unmock", "hoisted"];

fn is_vitest(source: &str) -> bool {
    source == "vitest" || source.ends_with("/vitest/dist/index.js")
}

/// Mocks must be known before the imports run, so they move above them.
fn hoist_mocks<'a>(
    program: &mut Program<'a>,
    allocator: &'a Allocator,
    ast: &AstBuilder<'a>,
) -> Result<(), Error> {
    let is_import = |statement: &Statement<'a>| match statement {
        Statement::VariableDeclaration(declaration) => {
            let init = declaration.declarations.first()?.init.as_ref()?;
            let Expression::AwaitExpression(wait) = init else {
                return None;
            };
            let Expression::CallExpression(call) = &wait.argument else {
                return None;
            };
            let Expression::Identifier(callee) = &call.callee else {
                return None;
            };
            let Some(Argument::StringLiteral(source)) = call.arguments.first() else {
                return None;
            };
            (callee.name == "__vite_ssr_import__")
                .then(|| source.value.as_str().is_some_and(is_vitest))
        }
        _ => None,
    };
    let is_hoisted = |statement: &Statement<'a>| match statement {
        Statement::ExpressionStatement(it) => vi_call(&it.expression, &HOISTED).is_some(),
        Statement::VariableDeclaration(it) => it.declarations.iter().any(|it| {
            it.init
                .as_ref()
                .is_some_and(|init| vi_call(init, &["hoisted"]).is_some())
        }),
        _ => false,
    };

    let mut exports = ArenaVec::new_in(&allocator);
    let mut vitest = ArenaVec::new_in(&allocator);
    let mut hoisted = ArenaVec::new_in(&allocator);
    let mut imports = ArenaVec::new_in(&allocator);
    let mut rest = ArenaVec::new_in(&allocator);
    for mut statement in program.body.take_in(&allocator) {
        if let Some(from_vitest) = is_import(&statement) {
            if from_vitest {
                &mut vitest
            } else {
                &mut imports
            }
            .push(statement);
        } else if is_hoisted(&statement) {
            if let Statement::ExpressionStatement(it) = &mut statement {
                MockPath(ast).visit_expression(&mut it.expression);
            }
            hoisted.push(statement);
        } else if vitest.is_empty() && imports.is_empty() && is_export(&statement) {
            exports.push(statement);
        } else {
            rest.push(statement);
        }
    }
    for group in [exports, vitest, hoisted, imports, rest] {
        program.body.extend(group);
    }

    // Vitest has rules of its own for calls inside a function or a block.
    let mut nested = NestedMock(false);
    for statement in &program.body {
        match statement {
            Statement::ExpressionStatement(it) => nested.visit_expression(&it.expression),
            statement => nested.visit_statement(statement),
        }
    }
    if nested.0 {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn is_export(statement: &Statement) -> bool {
    matches!(statement, Statement::ExpressionStatement(it)
        if matches!(&it.expression, Expression::CallExpression(call)
            if matches!(call.arguments.first(), Some(Argument::Identifier(first)) if first.name == "__vite_ssr_exports__")))
}

/// The generated exports say `Object.defineProperty`, and a file can have its own `Object`,
/// as the one that typebox exports.
fn protect_exports<'a>(program: &mut Program<'a>, ast: &AstBuilder<'a>) {
    for statement in program.body.iter_mut().filter(|it| is_export(it)) {
        if let Statement::ExpressionStatement(it) = statement
            && let Expression::CallExpression(call) = &mut it.expression
            && let Expression::StaticMemberExpression(callee) = &mut call.callee
            && let Expression::Identifier(object) = &mut callee.object
        {
            object.name = ast.allocator().alloc_str("globalThis.Object").into();
        }
    }
}

/// The source map as Vite has it, for a coverage report: positions that belong to no code of
/// the project would show up as code of the project. `fills_lines` is what that Vite does.
pub fn map_of_own_code(code: &str, map: &str, fills_lines: bool) -> String {
    // Data and assets have no map, because none of their code is the project's.
    const NOTHING: &str = r#"{"version":3,"sources":[],"names":[],"mappings":""}"#;
    let Ok(map) = SourceMap::from_json_string(map) else {
        return NOTHING.into();
    };
    // The exports, which get the position of what they export.
    let mut inside = false;
    let exports: Vec<_> = code
        .split('\n')
        .map(|line| {
            inside |= line.starts_with("globalThis.Object.defineProperty(__vite_ssr_exports__");
            let export = inside || line.starts_with("__vite_ssr_exportAll__(");
            inside &= line != "});";
            export
        })
        .collect();
    let mut last = None;
    let mut parts = map.into_parts();
    parts.tokens = parts
        .tokens
        .iter()
        .filter(|token| {
            let source = Some((token.get_src_line(), token.get_src_col()));
            // Oxc fills a line that has no position with the one before.
            let filled = token.get_dst_col() == 0 && source == last;
            last = source;
            (fills_lines || !filled)
                && !exports.get(token.get_dst_line() as usize).unwrap_or(&false)
        })
        .copied()
        .collect();
    parts.token_chunks = None;
    // Relative to the module, because `new URL('D:/x.ts', base)` takes `D:` for a protocol.
    for source in parts.sources.iter_mut().flatten() {
        if let Some(name) = Path::new(&**source).file_name() {
            *source = name.to_string_lossy().into_owned().into();
        }
    }
    SourceMap::from_parts(parts).to_json_string()
}

/// A comment before `export` belongs to a statement that is about to go. Coverage reads the
/// ones that say what to ignore.
fn keep_export_comments(program: &Program) {
    for statement in &program.body {
        let (export, declaration) = match statement {
            Statement::ExportDeclaration(it) => (it.node_id(), it.declaration.node_id()),
            Statement::ExportDefaultDeclaration(it) => (it.node_id(), it.declaration.node_id()),
            _ => continue,
        };
        for comment in &program.comments {
            if comment.node_id.get() == Some(export) {
                comment.node_id.set(Some(declaration));
            }
        }
    }
}

/// `name` became `module.name`, and `name()` became `(0, module.name)()`. The new code says that
/// it comes from the project but prints no position at its start. There, a coverage report and a
/// stack trace would show the code before it.
struct Imported;

impl<'a> VisitMut<'a> for Imported {
    fn visit_call_expression(&mut self, call: &mut CallExpression<'a>) {
        if let Expression::SequenceExpression(callee) = &mut call.callee
            && callee
                .expressions
                .first()
                .is_some_and(|it| it.span().is_empty())
        {
            // Without a place of its own, the call prints one.
            callee.span = SPAN;
        }
        walk_mut::walk_call_expression(self, call);
    }

    fn visit_static_member_expression(&mut self, member: &mut StaticMemberExpression<'a>) {
        if let Expression::Identifier(module) = &mut member.object
            && module.span.is_empty()
            && module.name.starts_with("__vite_ssr_import_")
        {
            module.span = member.span;
        }
        walk_mut::walk_static_member_expression(self, member);
    }
}

/// Turns `vi.mock(import('./x'))` into `vi.mock('./x')`.
struct MockPath<'b, 'a>(&'b AstBuilder<'a>);

impl<'a> VisitMut<'a> for MockPath<'_, 'a> {
    fn visit_call_expression(&mut self, call: &mut CallExpression<'a>) {
        let Some(Argument::CallExpression(inner)) = call.arguments.first() else {
            return;
        };
        if let Expression::Identifier(callee) = &inner.callee
            && callee.name == "__vite_ssr_dynamic_import__"
            && let Some(Argument::StringLiteral(path)) = inner.arguments.first()
        {
            let path = path.value;
            call.arguments[0] = Argument::new_string_literal(SPAN, path, None, self.0);
        }
    }
}

struct NestedMock(bool);

impl<'a> Visit<'a> for NestedMock {
    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.0 |= vi_call(&it.expression, &["mock", "unmock"]).is_some();
        walk::walk_expression_statement(self, it);
    }
}

/// `requests` receives every path the file can load.
pub fn package(
    text: &str,
    is_module: Option<bool>,
    requests: &mut Vec<(Request, String)>,
) -> Package {
    let allocator = Allocator::default();
    let text = match text.strip_prefix("#!") {
        Some(rest) => &rest[rest.find('\n').unwrap_or(rest.len())..],
        None => text,
    };
    // TypeScript in a package cannot run in Node either, so only JavaScript arrives here.
    let kind = match is_module {
        Some(true) => SourceType::mjs(),
        Some(false) => SourceType::cjs(),
        None => SourceType::unambiguous(),
    };
    let parsed = Parser::new(&allocator, text, kind).parse();
    let mut program = parsed.program;
    let is_module = is_module.unwrap_or_else(|| program.source_type.is_module());
    if !parsed.diagnostics.is_empty() {
        // Node will explain what is wrong if the file is really used.
        return Package::Native;
    }

    let mut loads = Loads {
        requests,
        imports: Vec::new(),
        waits: false,
        depth: 0,
    };
    loads.visit_program(&program);
    if !is_module {
        let mut code = String::with_capacity(text.len() + 64);
        let mut last = 0;
        for import in loads.imports {
            code.push_str(&text[last..import.start as usize]);
            code.push_str("__import");
            last = import.start as usize + "import".len();
        }
        code.push_str(&text[last..]);
        return Package::Cjs(code);
    }
    if loads.waits {
        return Package::Native;
    }

    let scoping = SemanticBuilder::new()
        .build(&program)
        .semantic
        .into_scoping();
    ModuleRunnerTransform::new().transform(&allocator, &mut program, scoping);
    let ast = AstBuilder::from_program(&allocator, &program);
    protect_exports(&mut program, &ast);
    // Nothing else waits at the top level, so without these the module runs in one go, as
    // `require()` of an ES module needs.
    for statement in &mut program.body {
        if let Statement::VariableDeclaration(declaration) = statement
            && let Some(Some(init)) = declaration
                .declarations
                .first_mut()
                .map(|it| it.init.as_mut())
            && let Expression::AwaitExpression(wait) = init
        {
            *init = wait.argument.take_in(&&allocator);
        }
    }
    Package::Esm(Codegen::new().build(&program).code)
}

struct Loads<'b> {
    requests: &'b mut Vec<(Request, String)>,
    imports: Vec<Span>,
    waits: bool,
    depth: u32,
}

impl Loads<'_> {
    fn add(&mut self, request: Request, literal: &StringLiteral) {
        if let Some(text) = literal.value.as_str() {
            self.requests.push((request, text.to_owned()));
        }
    }
}

impl<'a> Visit<'a> for Loads<'_> {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        self.add(Request::Import, &it.source);
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        self.add(Request::Import, &it.source);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.add(Request::Import, &it.source);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        self.imports.push(it.span());
        if let Expression::StringLiteral(source) = &it.source {
            self.add(Request::Dynamic, source);
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(callee) = &it.callee
            && callee.name == "require"
            && let Some(Argument::StringLiteral(source)) = it.arguments.first()
        {
            self.add(Request::Require, source);
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, it);
        self.depth -= 1;
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        self.waits |= self.depth == 0;
        walk::walk_await_expression(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.waits |= self.depth == 0 && it.r#await;
        walk::walk_for_of_statement(self, it);
    }
}
