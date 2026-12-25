//! Moves `vi.mock()`, `vi.unmock()` and `vi.hoisted()` above the imports, because mocks must be
//! known before the imports run. It works on code for Vite's module runner, from Rust or Vite.

use std::{collections::BTreeSet, path::Path};

use oxc::{
    allocator::{Allocator, ArenaVec, GetAllocator, TakeIn},
    ast::{ast::*, builder::AstBuilder},
    ast_visit::{Visit, VisitMut, walk, walk_mut},
    codegen::{Codegen, CodegenOptions},
    parser::Parser,
    span::{GetSpan, SPAN, SourceType, Span},
};
use oxc_sourcemap::{SourceMap, Token};

use crate::transform::Error;

const HOISTED: [&str; 1] = ["hoisted"];
const ALL: [&str; 3] = ["mock", "unmock", "hoisted"];

/// What Vitest thinks of the file.
pub struct Rules<'a> {
    /// The path that its messages show.
    pub file: &'a str,
    /// Before Vitest 5, calls inside of a function or a block move too.
    pub nested: bool,
}

/// Whether it is worth looking.
pub fn are_in(text: &str) -> bool {
    text.contains("mock") || text.contains("Mock") || text.contains("hoisted")
}

/// The call in `vi.mock()`, `await vi.hoisted()` and the like, when `expression` is one.
fn vi_call<'b, 'a>(
    expression: &'b Expression<'a>,
    names: &[&str],
    text: &'b str,
) -> Option<&'b CallExpression<'a>> {
    let call = match expression {
        Expression::AwaitExpression(wait) => return vi_call(&wait.argument, names, text),
        Expression::CallExpression(call) => call,
        _ => return None,
    };
    let (_, method) = method_of(call, text)?;
    names.contains(&method).then_some(call)
}

/// `vi` and `mock` of `vi.mock()`, also when `vi` became `__vite_ssr_import_0__.vi`. Vitest goes
/// by the name in the file, so `import { vi as other }` and `other.mock()` is none.
fn method_of<'b>(call: &'b CallExpression<'_>, text: &'b str) -> Option<(&'b str, &'b str)> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let object = match &member.object {
        Expression::Identifier(object) => object.name.as_str(),
        Expression::StaticMemberExpression(object) if matches!(&object.object, Expression::Identifier(it) if it.name.starts_with("__vite_ssr_import_")) =>
        {
            let written = text.get(object.span.start as usize..object.span.end as usize)?;
            // Vite wrote it.
            if written.starts_with("__vite_ssr_import_") {
                object.property.name.as_str()
            } else {
                written
            }
        }
        _ => return None,
    };
    matches!(object, "vi" | "vitest").then(|| (object, member.property.name.as_str()))
}

/// A call that Vitest hoists. `await` belongs to `vi.hoisted()` only.
fn hoistable<'b, 'a>(
    expression: &'b Expression<'a>,
    text: &'b str,
) -> Option<&'b CallExpression<'a>> {
    let names: &[_] = match expression {
        Expression::AwaitExpression(_) => &HOISTED,
        _ => &ALL,
    };
    vi_call(expression, names, text)
}

/// The call when all of the statement moves: `vi.mock()` or `const a = vi.hoisted()`.
fn hoistable_statement<'b, 'a>(
    statement: &'b Statement<'a>,
    text: &'b str,
) -> Option<&'b CallExpression<'a>> {
    match statement {
        Statement::ExpressionStatement(it) => hoistable(&it.expression, text),
        Statement::VariableDeclaration(it) => {
            vi_call(it.declarations.first()?.init.as_ref()?, &HOISTED, text)
        }
        _ => None,
    }
}

/// Vitest refuses `export const a = vi.hoisted()`. Returns why, and where it is.
pub fn exported(statement: &Statement, text: &str) -> Option<(String, usize)> {
    let value = match statement {
        Statement::ExportDeclaration(it) => match &it.declaration {
            Declaration::VariableDeclaration(it) => it.declarations.first()?.init.as_ref(),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(it) => it.declaration.as_expression(),
        _ => None,
    }?;
    let (object, method) = method_of(vi_call(value, &ALL, text)?, text)?;
    let why = if method == "hoisted" {
        "Cannot export hoisted variable. You can control hoisting behavior by placing the import from this file first.".to_owned()
    } else {
        let name = format!("{object}.{method}");
        format!(
            "Cannot export the result of \"{name}\". Remove export declaration because \"{name}\" doesn't return anything."
        )
    };
    Some((why, statement.span().start as usize))
}

/// `place` tells the line and the column that a byte of `text` has for the user.
pub fn hoist<'a>(
    program: &mut Program<'a>,
    ast: &AstBuilder<'a>,
    text: &str,
    rules: &Rules<'_>,
    place: &dyn Fn(usize) -> Option<(u32, u32)>,
) -> Result<(), Error> {
    let mut exports = ArenaVec::new_in(ast);
    let mut vitest = ArenaVec::new_in(ast);
    let mut hoisted = ArenaVec::new_in(ast);
    let mut imports = ArenaVec::new_in(ast);
    let mut rest = ArenaVec::new_in(ast);
    let mut mover = Mover {
        ast,
        text,
        moved: Vec::new(),
        guarded: false,
        in_source: false,
        misplaced: Vec::new(),
        inside: None,
        globals: BTreeSet::new(),
    };
    for mut statement in program.body.take_in(ast) {
        if let Some(source) = imported(&statement) {
            if source == "vitest" {
                &mut vitest
            } else {
                &mut imports
            }
            .push(statement);
        } else if hoistable_statement(&statement, text).is_some() {
            mover.take(statement);
        } else if vitest.is_empty() && imports.is_empty() && is_export(&statement) {
            exports.push(statement);
        } else {
            mover.visit_statement(&mut statement);
            rest.push(statement);
        }
        hoisted.extend(mover.moved.drain(..));
    }

    if let Some((outer, inner, at)) = mover.inside {
        let (line, column) = place(at).unwrap_or((1, 1));
        return Err(Error::Syntax {
            message: format!(
                "Cannot call {inner} inside {outer}: both methods are hoisted to the top of the file and not actually called inside each other."
            ),
            line,
            column,
        });
    }
    if !rules.nested && !mover.misplaced.is_empty() {
        return Err(misplaced(
            &mover.misplaced,
            mover.in_source,
            rules.file,
            place,
        ));
    }
    if vitest.is_empty() && !mover.globals.is_empty() {
        let names: Vec<_> = mover.globals.into_iter().collect();
        let names = names.join(", ");
        let import = format!("const {{ {names} }} = await __vite_ssr_import__(\"vitest\");");
        vitest.extend(parse(ast, &import));
    }
    for group in [exports, vitest, hoisted, imports, rest] {
        program.body.extend(group);
    }
    MockPath(ast).visit_program(program);
    Ok(())
}

/// What an `await __vite_ssr_import__()` at the top of the code loads.
fn imported<'b>(statement: &'b Statement<'_>) -> Option<&'b str> {
    let call = match statement {
        Statement::VariableDeclaration(it) => it.declarations.first()?.init.as_ref()?,
        Statement::ExpressionStatement(it) => &it.expression,
        _ => return None,
    };
    let Expression::AwaitExpression(wait) = call else {
        return None;
    };
    let Expression::CallExpression(call) = &wait.argument else {
        return None;
    };
    match (&call.callee, call.arguments.first()) {
        (Expression::Identifier(callee), Some(Argument::StringLiteral(source)))
            if callee.name == "__vite_ssr_import__" =>
        {
            let source = source.value.as_str()?;
            Some(source.strip_prefix("/@id/").unwrap_or(source))
        }
        _ => None,
    }
}

/// A getter for an export. They stay first, for files that import each other.
pub fn is_export(statement: &Statement) -> bool {
    matches!(statement, Statement::ExpressionStatement(it)
        if matches!(&it.expression, Expression::CallExpression(call)
            if matches!(&call.callee, Expression::Identifier(callee) if callee.name == "__vite_ssr_exportName__")
                || matches!(call.arguments.first(), Some(Argument::Identifier(first)) if first.name == "__vite_ssr_exports__")))
}

fn misplaced(
    calls: &[(String, usize)],
    guarded: bool,
    file: &str,
    place: &dyn Fn(usize) -> Option<(u32, u32)>,
) -> Error {
    let [s, were, they, theyll, them, their] = if calls.len() > 1 {
        ["s", "were", "they appear", "they", "them", "their"]
    } else {
        ["", "was", "it appears", "it", "it", "its"]
    };
    let top = if guarded {
        "the top level of the `if (import.meta.vitest)` block"
    } else {
        "the top level"
    };
    let lines: Vec<_> = calls
        .iter()
        .map(|(name, at)| match place(*at) {
            Some((line, column)) => format!("- {name} at {file}:{line}:{column}"),
            None => format!("- {name}"),
        })
        .collect();
    let (line, column) = place(calls[0].1).unwrap_or((1, 1));
    Error::Misplaced {
        message: format!(
            "{} call{s} in \"{file}\" {were} defined outside of the module's top level scope:\n\n{}\n\nAlthough {they} nested, {theyll} will be hoisted and executed before anything in this file. Move {them} to {top} to reflect {their} actual execution order.\nSee: https://vitest.dev/guide/mocking/modules#how-it-works",
            calls.len(),
            lines.join("\n"),
        ),
        line,
        column,
    }
}

/// Takes the calls out of functions and blocks.
struct Mover<'b, 'a> {
    ast: &'b AstBuilder<'a>,
    text: &'b str,
    moved: Vec<Statement<'a>>,
    /// Inside of `if (import.meta.vitest)`.
    guarded: bool,
    /// Something moved out of there.
    in_source: bool,
    misplaced: Vec<(String, usize)>,
    /// The first call inside of another one, as the names of both and its place.
    inside: Option<(String, String, usize)>,
    /// `vi` and `vitest`, where no import gives them.
    globals: BTreeSet<&'static str>,
}

/// As Vitest names a call in its messages.
fn name_of(call: &CallExpression, text: &str) -> String {
    let (object, method) = method_of(call, text).unwrap_or_default();
    let quoted = |span: Span| {
        let text = &text[span.start as usize..span.end as usize];
        format!("\"{}\"", text.trim_matches(['"', '\'', '`']))
    };
    let argument = match call.arguments.first() {
        Some(Argument::StringLiteral(path)) => quoted(path.span),
        Some(Argument::CallExpression(import)) => match import.arguments.first() {
            Some(Argument::StringLiteral(path)) if is_import(import) => {
                format!("import({})", quoted(path.span))
            }
            _ => String::new(),
        },
        _ => String::new(),
    };
    format!("{object}.{method}({argument})")
}

impl<'a> Mover<'_, 'a> {
    /// Moves a statement that is only such a call.
    fn take(&mut self, mut statement: Statement<'a>) {
        let Some(call) = hoistable_statement(&statement, self.text) else {
            return;
        };
        if let Expression::StaticMemberExpression(member) = &call.callee
            && let Expression::Identifier(object) = &member.object
        {
            let name = if object.name == "vi" { "vi" } else { "vitest" };
            self.globals.insert(name);
        }
        let mut inner = Inner {
            text: self.text,
            found: None,
        };
        for argument in &call.arguments {
            inner.visit_argument(argument);
        }
        if let Some((name, at)) = inner.found
            && self.inside.is_none()
        {
            self.inside = Some((name_of(call, self.text), name, at));
        }
        if self.guarded {
            self.in_source = true;
            // `var`, because the rest of the block reads it from outside of the new one.
            if let Statement::VariableDeclaration(it) = &mut statement {
                it.kind = VariableDeclarationKind::Var;
            }
            let guard = parse(self.ast, "if (__vite_ssr_import_meta__.vitest) {}");
            for mut guard in guard {
                if let Statement::IfStatement(it) = &mut guard
                    && let Statement::BlockStatement(block) = &mut it.consequent
                {
                    block.body.push(statement.take_in(self.ast));
                }
                self.moved.push(guard);
            }
        } else {
            self.moved.push(statement);
        }
    }

    /// `allowed` is the block of `if (import.meta.vitest)`.
    fn statements(&mut self, list: &mut ArenaVec<'a, Statement<'a>>, allowed: bool) {
        for statement in list {
            if let Some(call) = hoistable_statement(statement, self.text) {
                if !allowed {
                    let at = statement.span().start as usize;
                    self.misplaced.push((name_of(call, self.text), at));
                }
                self.take(statement.take_in(self.ast));
            } else {
                self.visit_statement(statement);
            }
        }
    }
}

impl<'a> VisitMut<'a> for Mover<'_, 'a> {
    fn visit_statements(&mut self, it: &mut ArenaVec<'a, Statement<'a>>) {
        self.statements(it, false);
    }

    fn visit_if_statement(&mut self, it: &mut IfStatement<'a>) {
        if !self.guarded && is_in_source(&it.test) {
            self.guarded = true;
            match &mut it.consequent {
                Statement::BlockStatement(block) => self.statements(&mut block.body, true),
                statement => self.visit_statement(statement),
            }
            if let Some(alternate) = &mut it.alternate {
                self.visit_statement(alternate);
            }
            self.guarded = false;
        } else {
            walk_mut::walk_if_statement(self, it);
        }
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Some(call) = hoistable(it, self.text) {
            let span = it.span();
            self.misplaced
                .push((name_of(call, self.text), span.start as usize));
            let call = it.take_in(self.ast);
            self.take(Statement::new_expression_statement(span, call, self.ast));
        } else {
            walk_mut::walk_expression(self, it);
        }
    }
}

/// `import.meta.vitest`, which only the test file itself has.
fn is_in_source(test: &Expression) -> bool {
    matches!(test, Expression::StaticMemberExpression(member)
        if member.property.name == "vitest"
            && matches!(&member.object, Expression::Identifier(it) if it.name == "__vite_ssr_import_meta__"))
}

/// Finds a call that moves, inside of another one.
struct Inner<'b> {
    text: &'b str,
    found: Option<(String, usize)>,
}

impl<'a> Visit<'a> for Inner<'_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.found.is_none()
            && method_of(it, self.text).is_some_and(|(_, method)| ALL.contains(&method))
        {
            self.found = Some((name_of(it, self.text), it.span.start as usize));
        } else {
            walk::walk_call_expression(self, it);
        }
    }
}

/// `import()`, as the module runner has it.
fn is_import(call: &CallExpression) -> bool {
    matches!(&call.callee, Expression::Identifier(it) if it.name == "__vite_ssr_dynamic_import__")
}

/// Turns `vi.mock(import('./x'))` into `vi.mock('./x')`.
struct MockPath<'b, 'a>(&'b AstBuilder<'a>);

impl<'a> VisitMut<'a> for MockPath<'_, 'a> {
    fn visit_call_expression(&mut self, call: &mut CallExpression<'a>) {
        walk_mut::walk_call_expression(self, call);
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return;
        };
        if !["mock", "unmock", "doMock", "doUnmock"].contains(&member.property.name.as_str()) {
            return;
        }
        let import = match call.arguments.first() {
            Some(Argument::CallExpression(import)) => import,
            Some(Argument::AwaitExpression(wait)) => match &wait.argument {
                Expression::CallExpression(import) => import,
                _ => return,
            },
            _ => return,
        };
        if is_import(import)
            && let Some(Argument::StringLiteral(path)) = import.arguments.first()
        {
            let path = path.value;
            call.arguments[0] = Argument::new_string_literal(SPAN, path, None, self.0);
        }
    }
}

/// Code of ours, which has no place in the user's file.
fn parse<'a>(ast: &AstBuilder<'a>, code: &str) -> ArenaVec<'a, Statement<'a>> {
    struct Placeless;
    impl<'a> VisitMut<'a> for Placeless {
        fn visit_span(&mut self, it: &mut Span) {
            *it = SPAN;
        }
    }
    let allocator: &'a Allocator = ast.allocator();
    let code = allocator.alloc_str(code);
    let mut program = Parser::new(allocator, code, SourceType::mjs())
        .parse()
        .program;
    Placeless.visit_program(&mut program);
    program.body
}

/// The same for code that Vite compiled. Returns the new code and its map, or `None` when
/// nothing moves.
pub fn hoist_compiled(
    code: &str,
    map: &str,
    rules: &Rules<'_>,
) -> Result<Option<(String, String)>, Error> {
    if !are_in(code) {
        return Ok(None);
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
    if !parsed.diagnostics.is_empty() {
        // The worker shows what is wrong with it.
        return Ok(None);
    }
    let mut program = parsed.program;
    let before = SourceMap::from_json_string(map).ok();
    let place = |offset: usize| {
        let map = before.as_ref()?;
        let (line, column) = crate::transform::line_and_column(code, offset);
        let table = map.generate_lookup_table();
        let token = map.lookup_token(&table, line - 1, column - 1)?;
        token.get_source_id()?;
        Some((token.get_src_line() + 1, token.get_src_col() + 1))
    };
    let ast = AstBuilder::from_program(&allocator, &program);
    hoist(&mut program, &ast, code, rules, &place)?;
    let output = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: before.is_some().then(|| Path::new("x.js").to_owned()),
            ..CodegenOptions::default()
        })
        .build(&program);
    let map = match (before, output.map) {
        (Some(before), Some(after)) => through(&before, &after).to_json_string(),
        _ => map.to_owned(),
    };
    Ok(Some((output.code, map)))
}

/// The map from the code of `after` to the sources of `before`.
fn through(before: &SourceMap<'_>, after: &SourceMap<'_>) -> SourceMap<'static> {
    let table = before.generate_lookup_table();
    let tokens = after.get_tokens().map(|token| {
        let found = token
            .get_source_id()
            .and_then(|_| before.lookup_token(&table, token.get_src_line(), token.get_src_col()));
        let (line, column) = (token.get_dst_line(), token.get_dst_col());
        match found {
            Some(it) => Token::new(
                line,
                column,
                it.get_src_line(),
                it.get_src_col(),
                it.get_source_id(),
                it.get_name_id(),
            ),
            None => Token::unmapped(line, column),
        }
    });
    let tokens = tokens.collect();
    let mut parts = before.clone().into_owned().into_parts();
    parts.tokens = tokens;
    parts.token_chunks = None;
    SourceMap::from_parts(parts)
}
