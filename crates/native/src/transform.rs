//! Turns one file into code the workers can run.
//!
//! The project's own files become what Vite's module runner expects, because Vitest's
//! worker runs them. Packages become plain functions that our loader runs, see `worker.mjs`.

use std::{path::Path, sync::LazyLock};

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
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{config::Jsx, expand, mocks};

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
    /// The same, for calls such as `vi.mock()` in a place where they do not belong.
    Misplaced {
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
    rules: &mocks::Rules<'_>,
    mut resolve: impl FnMut(&str) -> Option<String>,
) -> Result<Source, Error> {
    let allocator = Allocator::default();
    let kind = SourceType::from_path(path)
        .unwrap_or_default()
        .with_module(true);
    let expanded = expand::expand(text, kind, files)?;
    let globbed = expanded.is_some();
    let text = expanded.as_deref().unwrap_or(text);
    let parsed = Parser::new(&allocator, text, kind).parse();
    let mut program = parsed.program;
    if let Some(error) = parsed.diagnostics.into_iter().next() {
        let with_jsx = Parser::new(&allocator, text, kind.with_jsx(true)).parse();
        // Whether a .js file can hold JSX depends on the plugins of the project.
        return Err(if kind.is_javascript() && with_jsx.diagnostics.is_empty() {
            Error::Unsupported
        } else {
            syntax(&error, text)
        });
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
    let mut mocked = Mocks::default();
    mocked.visit_program(&program);
    if let Some((message, offset)) = program.body.iter().find_map(|it| mocks::exported(it, text)) {
        return Err(syntax_at(message, offset, text));
    }
    Specifiers {
        ast: &ast,
        resolve: &mut resolve,
    }
    .visit_program(&mut program);
    split_imports(&mut program, &ast);

    let scoping = SemanticBuilder::new()
        .build(&program)
        .semantic
        .into_scoping();
    keep_export_comments(&program);
    ModuleRunnerTransform::new().transform(&allocator, &mut program, scoping);
    protect_exports(&mut program, &ast);
    forgive_exports(&mut program, &ast);
    Imported.visit_program(&mut program);
    if mocks::are_in(text) {
        let place = |offset| Some(line_and_column(text, offset));
        mocks::hoist(&mut program, &ast, text, rules, &place)?;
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
        mocks: mocked.0,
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
    let (line, column) = line_and_column(text, offset);
    Error::Syntax {
        message,
        line,
        column,
    }
}

/// Both count from 1, and columns count as JavaScript does.
pub fn line_and_column(text: &str, offset: usize) -> (u32, u32) {
    let before = text.get(..offset).unwrap_or("");
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    (
        before.matches('\n').count() as u32 + 1,
        before[line_start..].encode_utf16().count() as u32 + 1,
    )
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
        let modern_target = ts.target.as_deref().is_some_and(|target| {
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

/// The generated exports say `Object.defineProperty`, and a file can have its own `Object`,
/// as the one that typebox exports.
fn protect_exports<'a>(program: &mut Program<'a>, ast: &AstBuilder<'a>) {
    for statement in program.body.iter_mut().filter(|it| mocks::is_export(it)) {
        if let Statement::ExpressionStatement(it) = statement
            && let Expression::CallExpression(call) = &mut it.expression
            && let Expression::StaticMemberExpression(callee) = &mut call.callee
            && let Expression::Identifier(object) = &mut callee.object
        {
            object.name = ast.allocator().alloc_str("globalThis.Object").into();
        }
    }
}

/// In a circle of imports, a file can read a value before it exists. For Vite that is
/// `undefined`, and in the generated code it would be an error.
fn forgive_exports<'a>(program: &mut Program<'a>, ast: &AstBuilder<'a>) {
    for statement in program.body.iter_mut().filter(|it| mocks::is_export(it)) {
        if let Statement::ExpressionStatement(it) = statement
            && let Expression::CallExpression(call) = &mut it.expression
            && let Some(Argument::ObjectExpression(descriptor)) = call.arguments.last_mut()
            && let Some(ObjectPropertyKind::MethodProperty(getter)) =
                descriptor.properties.last_mut()
            && let Some(body) = &mut getter.value.body
        {
            let read = body.statements.take_in(ast);
            let handler = CatchClause::boxed(SPAN, None, BlockStatement::boxed(SPAN, [], ast), ast);
            let block = BlockStatement::boxed(SPAN, read, ast);
            body.statements.push(Statement::new_try_statement(
                SPAN,
                block,
                Some(handler),
                None,
                ast,
            ));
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

/// `import a, * as b` as two imports, because the transform forgets the first name.
fn split_imports<'a>(program: &mut Program<'a>, ast: &AstBuilder<'a>) {
    let mut index = 0;
    while index < program.body.len() {
        if let Statement::ImportDeclaration(import) = &mut program.body[index]
            && let Some(specifiers) = &mut import.specifiers
            && matches!(
                specifiers[..],
                [_, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)]
            )
        {
            let default = specifiers.remove(0);
            let alone = ImportDeclaration::boxed(
                import.span,
                Some(ArenaVec::from_value_in(default, ast)),
                import.source.clone(),
                import.phase,
                None,
                import.import_kind,
                ast,
            );
            program
                .body
                .insert(index, Statement::ImportDeclaration(alone));
        }
        index += 1;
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

/// Whether the code of a package has the syntax of ES modules.
pub fn is_module(text: &str) -> bool {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:import|export)\b").unwrap());
    WORDS.is_match(text) && {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, text, SourceType::unambiguous()).parse();
        parsed.program.source_type.is_module()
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

    let ast = AstBuilder::from_program(&allocator, &program);
    split_imports(&mut program, &ast);
    let scoping = SemanticBuilder::new()
        .build(&program)
        .semantic
        .into_scoping();
    ModuleRunnerTransform::new().transform(&allocator, &mut program, scoping);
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
