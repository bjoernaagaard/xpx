use std::borrow::Cow;

use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::helpers::{any_over_expr, is_compound_statement, is_docstring_stmt};
use ruff_python_ast::token::{Token, TokenKind, Tokens, parenthesized_range};
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{
    Alias, AnyNodeRef, ArgOrKeyword, Arguments, Expr, Keyword, Stmt, StmtFor, UnaryOp,
};
use ruff_python_importer::Insertion;
use ruff_python_semantic::{BindingId, BindingKind, Imported, ScopeId, ScopeKind, SemanticModel};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::diagnostic::IMPORT_ALIAS_ISOLATION_GROUP;
use crate::registry::Pack;

/// Before Python 3.12 a nested string cannot reuse the f-string delimiter.
/// Template strings expose the spelling of every interpolation at runtime.
pub(crate) fn in_f_string(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_expressions()
        .any(|expr| matches!(expr, Expr::FString(_) | Expr::TString(_)))
}

/// Preserve token boundaries in `return[...]` and `f()if ...`, and restore
/// implicit line joining when the replacement drops enclosing delimiters.
pub(crate) fn expression_edit(
    checker: &Checker<'_>,
    range: TextRange,
    mut replacement: String,
) -> Edit {
    if replacement.contains(['\n', '\r'])
        || checker
            .tokens()
            .after(range.end())
            .first()
            .is_some_and(|t| t.start() == range.end() && t.kind().is_keyword())
    {
        replacement.insert(0, '(');
        replacement.push(')');
    }
    if !replacement.starts_with('(')
        && checker
            .tokens()
            .before(range.start())
            .last()
            .is_some_and(|t| t.end() == range.start() && t.kind().is_keyword())
    {
        replacement.insert(0, ' ');
    }
    Edit::range_replacement(replacement, range)
}

/// `for target in iterable`, ready for a comprehension, when `statement` can become one.
///
/// An `async for` or an `else` cannot. Neither can a loop whose target is read after the loop, or
/// one in a class body, where a comprehension does not see the names of the class.
pub(crate) fn comprehension_clause(checker: &Checker<'_>, statement: &StmtFor) -> Option<String> {
    if statement.is_async
        || !statement.orelse.is_empty()
        || checker.semantic().current_scope().kind.is_class()
        || is_target_read_after(checker, statement)
        || binds_or_suspends(&statement.iter)
    {
        return None;
    }
    Some(format!(
        "for {} in {}",
        checker.slice(range_in_parent(
            checker,
            &statement.target,
            statement.into()
        )),
        iterable_source(checker, &statement.iter, statement.into())
    ))
}

/// Returns `true` if a variable that the loop binds is read outside the loop.
pub(crate) fn is_target_read_after(checker: &Checker<'_>, statement: &StmtFor) -> bool {
    any_over_expr(
        &statement.target,
        |expr| matches!(expr, Expr::Name(name) if is_read_outside(checker, name.id.as_str(), statement.range())),
    )
}

/// Source of the iterable of a loop, with parentheses where only a `for` statement can omit them.
pub(crate) fn iterable_source(
    checker: &Checker<'_>,
    iterable: &Expr,
    parent: AnyNodeRef<'_>,
) -> String {
    let range = range_in_parent(checker, iterable, parent);
    let source = checker.slice(range);
    let needs_parentheses = range == iterable.range()
        && match iterable {
            Expr::Tuple(tuple) => !tuple.parenthesized,
            Expr::If(_) | Expr::Lambda(_) => true,
            _ => false,
        };
    if needs_parentheses {
        format!("({source})")
    } else {
        source.to_string()
    }
}

/// Returns `true` for an expression that a comprehension cannot hold or would scope differently:
/// a walrus, `yield` or `await`.
pub(crate) fn binds_or_suspends(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        matches!(
            inner,
            Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Await(_)
        )
    })
}

/// Returns `true` if a read of `name`, as bound in the current scope, sits outside `range`.
fn is_read_outside(checker: &Checker<'_>, name: &str, range: TextRange) -> bool {
    let semantic = checker.semantic();
    checker.externally_rebound(semantic.scope_id, name)
        || semantic.current_scope().get_all(name).any(|id| {
            let binding = semantic.binding(id);
            matches!(
                binding.kind,
                BindingKind::Global(_) | BindingKind::Nonlocal(_, _)
            ) || binding
                .references()
                .any(|id| !range.contains_range(semantic.reference(id).range()))
        })
}

/// Range of `expr`, including the parentheses that it has inside `parent`.
pub(crate) fn range_in_parent(
    checker: &Checker<'_>,
    expr: &Expr,
    parent: AnyNodeRef<'_>,
) -> TextRange {
    parenthesized_range(expr.into(), parent, checker.tokens()).unwrap_or_else(|| expr.range())
}

/// The indentation of a statement that starts its own logical line, where a statement fits before it.
pub(crate) fn own_line_indentation<'a>(checker: &Checker<'a>, stmt: &Stmt) -> Option<&'a str> {
    let source = checker.source();
    if checker
        .indexer()
        .preceded_by_continuations(stmt.start(), source)
        .is_some()
    {
        return None;
    }
    indentation(source, stmt)
}

pub(crate) fn has_comment(checker: &Checker<'_>, range: TextRange) -> bool {
    !checker
        .indexer()
        .comment_ranges()
        .comments_in_range(range)
        .is_empty()
}

/// An unsafe fix that deletes `range`, unless that would drop a comment.
pub(crate) fn deletion(checker: &Checker<'_>, range: TextRange) -> Option<Fix> {
    (!has_comment(checker, range)).then(|| Fix::unsafe_edit(Edit::range_deletion(range)))
}

/// The last argument, including parentheses. A bare generator cannot take a sibling.
pub(crate) fn last_argument_range(
    checker: &Checker<'_>,
    arguments: &Arguments,
) -> Option<TextRange> {
    match arguments.iter_source_order().last()? {
        ArgOrKeyword::Arg(Expr::Generator(generator)) if !generator.parenthesized => None,
        ArgOrKeyword::Arg(argument) => Some(range_in_parent(checker, argument, arguments.into())),
        ArgOrKeyword::Keyword(keyword) => Some(keyword.range()),
    }
}

/// Insert before a trailing comma, retaining parentheses around the last argument.
pub(crate) fn append_argument_edit(
    checker: &Checker<'_>,
    arguments: &Arguments,
    argument: &str,
) -> Option<Edit> {
    if arguments.is_empty() {
        return Some(Edit::insertion(
            argument.into(),
            arguments.inner_range().start(),
        ));
    }
    Some(Edit::insertion(
        format!(", {argument}"),
        last_argument_range(checker, arguments)?.end(),
    ))
}

pub(crate) fn append_argument(
    checker: &Checker<'_>,
    arguments: &Arguments,
    argument: &str,
) -> Option<Fix> {
    append_argument_edit(checker, arguments, argument).map(Fix::unsafe_edit)
}

pub(crate) fn append_non_generator_argument(
    checker: &Checker<'_>,
    args: &Arguments,
    argument: &str,
) -> Option<Edit> {
    if args.args.iter().any(Expr::is_generator_expr) {
        return None;
    }
    append_argument_edit(checker, args, argument)
}

pub(crate) fn append_keyword_without_comments(
    checker: &Checker<'_>,
    args: &Arguments,
    keyword: &str,
) -> Option<Edit> {
    if checker.indexer().comment_ranges().intersects(args.range()) {
        return None;
    }
    if args.is_empty() {
        return Some(Edit::insertion(keyword.into(), args.inner_range().end()));
    }
    append_non_generator_argument(checker, args, keyword)
}

/// Add `keyword` (written as `name=value`) after the last argument and any trailing comma.
pub(crate) fn append_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    keyword: &str,
) -> Option<Edit> {
    // `f(x for x in y)` takes a second argument only after the generator gets parentheses.
    if matches!(&*arguments.args, [Expr::Generator(generator)] if !generator.parenthesized) {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(arguments.range())
        .iter()
        .rev()
        .filter(|token| !token.kind().is_trivia())
        .nth(1)?;
    let separator = match last.kind() {
        _ if arguments.is_empty() => "",
        TokenKind::Comma => " ",
        _ => ", ",
    };
    Some(Edit::insertion(format!("{separator}{keyword}"), last.end()))
}

/// Set a keyword unless its value contains or touches a comment.
pub(crate) fn set_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    if arguments.find_keyword(name).is_some_and(|kw| {
        checker
            .indexer()
            .comment_ranges()
            .intersects(kw.value.range())
    }) {
        return None;
    }
    set_keyword_value(checker, arguments, name, value)
}

/// Replace the entire value, or append the keyword if absent.
pub(crate) fn set_keyword_value(
    checker: &Checker<'_>,
    arguments: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    match arguments.find_keyword(name) {
        Some(keyword) => Some(Edit::range_replacement(
            value.to_string(),
            keyword.value.range(),
        )),
        None => append_keyword(checker, arguments, &format!("{name}={value}")),
    }
}

/// Returns `true` if the last argument has a comma after it.
pub fn has_trailing_comma(checker: &Checker<'_>, arguments: &Arguments) -> bool {
    checker
        .tokens()
        .in_range(arguments.inner_range())
        .iter()
        .rfind(|token| {
            !matches!(
                token.kind(),
                TokenKind::NonLogicalNewline | TokenKind::Comment
            )
        })
        .is_some_and(|token| token.kind() == TokenKind::Comma)
}

/// Returns `true` when `expr` is a pure scalar literal constant (`int`, `float`, `complex`, `str`,
/// `bytes`, `bool`, `None`, or unary `+`/`-` applied to a numeric literal).
///
/// Such expressions are provably side-effect-free, exception-free, and hashable when dropped,
/// reordered, or eagerly evaluated.
#[must_use]
pub fn is_scalar_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub) => {
            matches!(unary.operand.as_ref(), Expr::NumberLiteral(_))
        }
        _ => false,
    }
}

/// Build a token-accurate [`Edit`] removing `keyword` and its delimiter comma from `arguments`.
///
/// Returns `None` if removing the argument would drop a comment (either inside the keyword or
/// adjacent to its delimiter comma) or if the delimiter layout is ambiguous.
#[must_use]
pub fn remove_keyword_argument(
    arguments: &Arguments,
    keyword: &Keyword,
    tokens: &Tokens,
    source: &str,
) -> Option<Edit> {
    let kw_range = keyword.range();
    let args_range = arguments.range();

    // Never silently delete comments inside the keyword argument itself (e.g. `reindex=(\n# note\nFalse)`).
    if tokens
        .in_range(kw_range)
        .iter()
        .any(|t| t.kind() == TokenKind::Comment)
    {
        return None;
    }

    // Case 1: preceding comma (`foo(a=1, target=2)`).
    let before_tokens = tokens.in_range(TextRange::new(args_range.start(), kw_range.start()));
    if let Some(comma) = preceding_comma(before_tokens) {
        return Some(Edit::range_deletion(TextRange::new(
            comma.start(),
            kw_range.end(),
        )));
    }

    // Case 2: following comma (`foo(target=2, a=1)` or trailing comma).
    let after_tokens = tokens.in_range(TextRange::new(kw_range.end(), args_range.end()));
    if let Some(comma) = following_comma(after_tokens) {
        let mut end = comma.end();
        let tail = &source[usize::from(end)..usize::from(args_range.end())];
        let horiz_ws = tail.len() - tail.trim_start_matches([' ', '\t']).len();
        end += TextSize::try_from(horiz_ws).ok()?;
        return Some(Edit::range_deletion(TextRange::new(kw_range.start(), end)));
    }

    // Case 3: sole argument (`foo(target=2)`), only if no stray comma remains after the keyword.
    if arguments.len() == 1 && !after_tokens.iter().any(|t| t.kind() == TokenKind::Comma) {
        return Some(Edit::range_deletion(kw_range));
    }

    None
}

fn preceding_comma(tokens: &[Token]) -> Option<Token> {
    for &token in tokens.iter().rev() {
        match token.kind() {
            TokenKind::NonLogicalNewline | TokenKind::Newline => {}
            TokenKind::Comma => return Some(token),
            // Any comment or other token between the comma and keyword makes deletion unsafe.
            _ => return None,
        }
    }
    None
}

fn following_comma(tokens: &[Token]) -> Option<Token> {
    for &token in tokens {
        match token.kind() {
            TokenKind::NonLogicalNewline | TokenKind::Newline => {}
            TokenKind::Comma => return Some(token),
            _ => return None,
        }
    }
    None
}

/// Insert a top-level import statement (e.g. `"import numpy as np"` or `"from math import sqrt"`)
/// after any module docstring and leading import block using `ruff_python_importer::Insertion`.
#[must_use]
pub fn insert_import_statement(checker: &Checker<'_>, import_stmt: &str) -> Edit {
    let body = checker.module_body();
    let mut last_import: Option<&Stmt> = None;
    for (idx, stmt) in body.iter().enumerate() {
        if idx == 0 && is_docstring_stmt(stmt) {
            continue;
        }
        if matches!(stmt, Stmt::Import(_) | Stmt::ImportFrom(_)) {
            last_import = Some(stmt);
        } else {
            break;
        }
    }
    let insertion = if let Some(stmt) = last_import {
        Insertion::end_of_statement(stmt, checker.source(), checker.stylist())
    } else {
        Insertion::start_of_file(body, checker.source(), checker.stylist(), None)
    };
    insertion.into_edit(import_stmt)
}

/// Ensure `import <module>` (or `import <module> as <alias>`) exists at top level, returning an
/// [`Edit`] only when not already imported with that bound name.
#[must_use]
pub fn ensure_import(checker: &Checker<'_>, module: &str, alias: Option<&str>) -> Option<Edit> {
    // Most insertions introduce a fresh name. Avoid a full module scan for every
    // diagnostic when the semantic model proves the name is absent.
    let bound = alias.unwrap_or_else(|| module.split_once('.').map_or(module, |(root, _)| root));
    if checker.semantic().global_scope().has(bound) {
        for stmt in checker.module_body() {
            let Stmt::Import(import_stmt) = stmt else {
                continue;
            };
            for name in &import_stmt.names {
                if name.name.as_str() == module && name.asname.as_deref().map(str::trim) == alias {
                    return None;
                }
            }
        }
    }
    let stmt = match alias {
        Some(asname) => format!("import {module} as {asname}"),
        None => format!("import {module}"),
    };
    Some(insert_import_statement(checker, &stmt))
}

/// Ensure `from <module> import <member>` exists at top level, extending an existing
/// `from <module> import ...` statement when present or inserting a new one otherwise.
#[must_use]
pub fn ensure_from_import(checker: &Checker<'_>, module: &str, member: &str) -> Option<Edit> {
    ensure_from_import_before(checker, module, member, None)
}

fn ensure_from_import_before(
    checker: &Checker<'_>,
    module: &str,
    member: &str,
    before: Option<TextSize>,
) -> Option<Edit> {
    let mut earlier_stmt: Option<&Stmt> = None;
    let mut any_stmt: Option<&Stmt> = None;
    for stmt in checker.module_body() {
        let Stmt::ImportFrom(import_from) = stmt else {
            continue;
        };
        if import_from.level != 0 || import_from.module.as_deref() != Some(module) {
            continue;
        }
        if import_from
            .names
            .iter()
            .any(|a| a.name.as_str() == member && a.asname.is_none())
        {
            return None;
        }
        if !import_from.names.iter().any(|a| a.name.as_str() == "*") {
            any_stmt = Some(stmt);
            if before.is_some_and(|limit| stmt.end() <= limit) {
                earlier_stmt = Some(stmt);
            }
        }
    }
    if let Some(stmt) = earlier_stmt.or(any_stmt)
        && let Some(insertion) = Insertion::existing_import(stmt, checker.tokens())
    {
        return Some(insertion.into_edit(member));
    }
    let stmt = format!("from {module} import {member}");
    Some(insert_import_statement(checker, &stmt))
}

/// Target for [`resolve_or_import`].
#[derive(Clone, Copy)]
pub enum ImportTarget<'a> {
    /// Resolve an existing binding for `alias` or `module`, or insert `import <module> as <alias>`.
    Module { module: &'a str, alias: &'a str },
    /// Resolve an existing binding for `alias` only, or insert `import <module> as <alias>`.
    ModuleAlias { module: &'a str, alias: &'a str },
    /// Resolve an existing binding for `member` from `module`, or insert `from <module> import <member>`.
    Member { module: &'a str, member: &'a str },
    /// Resolve an existing `member` or qualified `module` alias, or insert `import <module> as <alias>`.
    ModuleMember {
        module: &'a str,
        alias: &'a str,
        member: &'a str,
    },
}

/// Returns `true` when the module has star imports, but every top-level star import sits inside
/// an unreachable `if False:` branch with no other compound statements at module scope.
#[must_use]
pub fn has_only_dead_star_imports(checker: &Checker<'_>) -> bool {
    checker.semantic().global_scope().uses_star_imports()
        && checker.module_body().iter().all(|stmt| match stmt {
            Stmt::ImportFrom(import) => !import.names.iter().any(|a| a.name.as_str() == "*"),
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => true,
            Stmt::If(branch) => {
                matches!(&*branch.test, Expr::BooleanLiteral(b) if !b.value)
                    && branch.elif_else_clauses.is_empty()
            }
            _ => !is_compound_statement(stmt),
        })
}

/// Import edits and their required isolation travel together, including when a fix
/// only references an existing alias and needs no insertion.
#[derive(Default)]
pub(crate) struct ImportEdit {
    pub(crate) edit: Option<Edit>,
    pub(crate) isolation: IsolationLevel,
}

impl ImportEdit {
    /// Both names require the same import or at most one needs an insertion.
    pub(crate) fn combine(self, other: Self) -> Self {
        Self {
            edit: self.edit.or(other.edit),
            isolation: if self.isolation == IsolationLevel::NonOverlapping {
                other.isolation
            } else {
                self.isolation
            },
        }
    }

    // Rules returning just an Edit can still isolate an insertion by its identity.
    // Reuse has no edit to identify, so conservatively defer it in those callers.
    pub(crate) fn into_edits<N>(self, checker: &Checker<'_>, name: N) -> Option<(N, Option<Edit>)> {
        if self.isolation != IsolationLevel::NonOverlapping {
            let edit = self.edit.as_ref()?;
            let mut isolated = checker.isolated_edits.borrow_mut();
            if !isolated.contains(edit) {
                isolated.insert(edit.clone());
            }
        }
        Some((name, self.edit))
    }

    // The CLI filters severity after Checker returns. If the rename is filtered,
    // grouped uses still apply one per pass, up to MAX_FIX_ITERATIONS per run.
    pub(crate) fn reuse(checker: &Checker<'_>, head: &str) -> Self {
        let mut import = Self::default();
        if checker.alias_renames().reuses_alias(checker, head) {
            import.isolation = IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP);
        }
        import
    }
}

/// Resolve an existing scope-safe import for `target` at `offset`, or build an insertion [`Edit`]
/// when the bound name is available and safe to insert before `offset`.
///
/// Returns `None` when any wildcard import is in scope, an existing binding is conditional,
/// rebound, mixed across `SubmoduleImport` and direct `Import` kinds, non-NFKC normalized,
/// subject to class-scope `_...__...` mangling/dunder/cell collisions, declared `global`,
/// shadowed by an unbound local/module binding (`x: T`, `del x`, `del (x, ...)`, `except ... as x`)
/// or PEP 695 type parameter, or declared after `offset`. Insertions must precede the use.
/// A conflicting rename can be isolated by the insertion edit. Without an edit, this
/// helper defers reuse of an alias that may be renamed.
#[must_use]
pub fn resolve_or_import<'a>(
    checker: &Checker<'_>,
    target: ImportTarget<'a>,
    offset: TextSize,
) -> Option<(Cow<'a, str>, Option<Edit>)> {
    let (name, import) = resolve_import(checker, target, offset)?;
    import.into_edits(checker, name)
}

pub(crate) fn resolve_import<'a>(
    checker: &Checker<'_>,
    target: ImportTarget<'a>,
    offset: TextSize,
) -> Option<(Cow<'a, str>, ImportEdit)> {
    let semantic = checker.semantic();
    if semantic
        .current_scopes()
        .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let exec_scope = effective_execution_scope(semantic);
    match target {
        ImportTarget::Module { module, alias } | ImportTarget::ModuleAlias { module, alias } => {
            let allow_bare = matches!(target, ImportTarget::Module { .. });
            let matches_module = |segs: &[&str]| segs.iter().copied().eq(module.split('.'));
            if is_valid_import_binding(
                checker,
                alias,
                offset,
                exec_scope,
                ImportBindingKind::Direct,
                matches_module,
            ) {
                return Some((Cow::Borrowed(alias), ImportEdit::reuse(checker, alias)));
            }
            if allow_bare
                && !module.contains('.')
                && is_valid_import_binding(
                    checker,
                    module,
                    offset,
                    exec_scope,
                    ImportBindingKind::Direct,
                    matches_module,
                )
            {
                return Some((Cow::Borrowed(module), ImportEdit::reuse(checker, module)));
            }
            let edit = insert_if_safe(checker, module, alias, offset, exec_scope, || {
                ensure_import(checker, module, (alias != module).then_some(alias))
            })?;
            Some((Cow::Borrowed(alias), edit))
        }
        ImportTarget::Member { module, member } => {
            if is_valid_import_binding(
                checker,
                member,
                offset,
                exec_scope,
                ImportBindingKind::Direct,
                |segs| segs.iter().copied().eq(module.split('.').chain([member])),
            ) {
                return Some((Cow::Borrowed(member), ImportEdit::reuse(checker, member)));
            }
            let edit = insert_if_safe(checker, module, member, offset, exec_scope, || {
                ensure_from_import_before(checker, module, member, Some(offset))
            })?;
            Some((Cow::Borrowed(member), edit))
        }
        ImportTarget::ModuleMember {
            module,
            alias,
            member,
        } => resolve_module_member(checker, module, alias, member, offset, exec_scope),
    }
}

fn resolve_module_member<'a>(
    checker: &Checker<'_>,
    module: &'a str,
    alias: &'a str,
    member: &'a str,
    offset: TextSize,
    exec_scope: ScopeId,
) -> Option<(Cow<'a, str>, ImportEdit)> {
    if is_valid_import_binding(
        checker,
        member,
        offset,
        exec_scope,
        ImportBindingKind::Direct,
        |segs| segs.iter().copied().eq(module.split('.').chain([member])),
    ) {
        return Some((Cow::Borrowed(member), ImportEdit::reuse(checker, member)));
    }
    if is_valid_import_binding(
        checker,
        alias,
        offset,
        exec_scope,
        ImportBindingKind::Direct,
        |segs| segs.iter().copied().eq(module.split('.')),
    ) {
        return Some((
            Cow::Owned(format!("{alias}.{member}")),
            ImportEdit::reuse(checker, alias),
        ));
    }
    let semantic = checker.semantic();
    if let Some(imported) = semantic.resolve_qualified_import_name(module, member) {
        let imported_name = imported.into_name();
        if imported_name.contains('.') {
            let head = imported_name.split('.').next().unwrap_or(&imported_name);
            let kind = if module.contains('.')
                && imported_name
                    .strip_suffix(member)
                    .and_then(|prefix| prefix.strip_suffix('.'))
                    == Some(module)
            {
                ImportBindingKind::Submodule
            } else {
                ImportBindingKind::Direct
            };
            if is_valid_import_binding(checker, head, offset, exec_scope, kind, |segs| {
                segs.iter().copied().eq(module.split('.'))
            }) {
                let import = ImportEdit::reuse(checker, head);
                return Some((Cow::Owned(imported_name), import));
            }
        }
    }
    let edit = insert_if_safe(checker, module, alias, offset, exec_scope, || {
        ensure_import(checker, module, (alias != module).then_some(alias))
    })?;
    Some((Cow::Owned(format!("{alias}.{member}")), edit))
}

/// Returns `true` when `name` is unambiguously, unconditionally imported as `expected` in the
/// current scope before `offset` (allowing dead `if False: from ... import *` branches at module
/// scope, and respecting unbound-binding shadowing guards).
#[must_use]
pub fn has_valid_import_binding(
    checker: &Checker<'_>,
    name: &str,
    expected: &[&str],
    offset: TextSize,
) -> bool {
    if has_live_star_import(checker) {
        return false;
    }
    let exec_scope = effective_execution_scope(checker.semantic());
    is_valid_import_binding(
        checker,
        name,
        offset,
        exec_scope,
        ImportBindingKind::Direct,
        |segs| segs == expected,
    )
}

fn effective_execution_scope(semantic: &SemanticModel<'_>) -> ScopeId {
    semantic
        .scopes
        .ancestor_ids(semantic.scope_id)
        .find(|&id| {
            !matches!(
                semantic.scopes[id].kind,
                ScopeKind::Generator { .. } | ScopeKind::Lambda(_)
            )
        })
        .unwrap_or(semantic.scope_id)
}

fn type_params_contain(type_params: Option<&ruff_python_ast::TypeParams>, name: &str) -> bool {
    type_params.is_some_and(|params| {
        params
            .type_params
            .iter()
            .any(|tp| tp.name().as_str() == name)
    })
}

/// Returns `true` if `name` has an unbound local/module binding (`name: T`, `del name`,
/// `del (name, ...)`, `except ... as name`) or enclosing PEP 695 type parameter that shadows an
/// outer binding or collides with a new module-level import.
fn is_shadowed_by_unbound_binding(
    checker: &Checker<'_>,
    name: &str,
    offset: TextSize,
    exec_scope: ScopeId,
    stop_before: Option<ScopeId>,
) -> bool {
    let semantic = checker.semantic();
    let effective_offset = semantic
        .current_expression()
        .map_or(offset, |expr| offset.max(expr.start()));
    let stop_range = stop_before.and_then(|sid| match semantic.scopes[sid].kind {
        ScopeKind::Function(f) => Some(f.range()),
        ScopeKind::Class(c) => Some(c.range()),
        _ => None,
    });
    for stmt in semantic.current_statements() {
        if stop_range == Some(stmt.range()) {
            break;
        }
        let shadowed = match stmt {
            Stmt::FunctionDef(f) => {
                type_params_contain(f.type_params.as_deref(), name)
                    && !f
                        .decorator_list
                        .iter()
                        .any(|d| d.range().contains(effective_offset))
                    && !f.parameters.iter().any(|p| {
                        p.default()
                            .is_some_and(|d| d.range().contains(effective_offset))
                    })
            }
            Stmt::ClassDef(c) => {
                type_params_contain(c.type_params.as_deref(), name)
                    && !c
                        .decorator_list
                        .iter()
                        .any(|d| d.range().contains(effective_offset))
            }
            Stmt::TypeAlias(ta) => type_params_contain(ta.type_params.as_deref(), name),
            _ => false,
        };
        if shadowed {
            return true;
        }
    }
    for sid in semantic.scopes.ancestor_ids(semantic.scope_id) {
        if Some(sid) == stop_before {
            break;
        }
        let scope = &semantic.scopes[sid];
        let shadows = match scope.kind {
            ScopeKind::Function(_) => true,
            ScopeKind::Class(_) => sid == exec_scope,
            ScopeKind::Module => stop_before.is_none(),
            _ => false,
        };
        if shadows
            && scope
                .get_all(name)
                .any(|bid| semantic.binding(bid).is_unbound())
        {
            return true;
        }
    }
    false
}

/// File-wide evidence for renames. Raw token spellings are intentional: a normalized
/// binding does not guarantee that all its source occurrences can be rewritten.
pub(crate) struct TokenRenameIndex<'a> {
    blocked: bool,
    idents: FxHashMap<&'a str, (usize, Option<TextRange>)>,
    soft_keywords: FxHashMap<&'a str, usize>,
    strings: Vec<&'a str>,
}

impl<'a> TokenRenameIndex<'a> {
    pub(crate) fn build(checker: &Checker<'a>) -> Self {
        let mut blocked = checker
            .semantic()
            .scopes
            .iter()
            .any(ruff_python_semantic::Scope::uses_star_imports);
        let mut idents: FxHashMap<&'a str, (usize, Option<TextRange>)> = FxHashMap::default();
        let mut soft_keywords = FxHashMap::default();
        let mut strings = Vec::new();
        for token in checker.tokens() {
            match token.kind() {
                kind if kind == TokenKind::Identifier || kind.is_soft_keyword() => {
                    let slice = checker.slice(token);
                    if kind.is_soft_keyword() {
                        *soft_keywords.entry(slice).or_default() += 1;
                    }
                    let entry = idents.entry(slice).or_insert((0, Some(token.range())));
                    entry.0 += 1;
                    if entry.0 > 1 {
                        entry.1 = None;
                    }
                }
                TokenKind::String => strings.push(checker.slice(token)),
                TokenKind::FStringStart | TokenKind::TStringStart => blocked = true,
                _ => {}
            }
        }
        Self {
            blocked,
            idents,
            soft_keywords,
            strings,
        }
    }
}

pub(crate) fn rename_allowed(
    checker: &Checker<'_>,
    id: BindingId,
    old: &str,
    name: &str,
    imported: Option<TextRange>,
    include_soft_keywords: bool,
) -> bool {
    let sem = checker.semantic();
    let binding = sem.binding(id);
    let scope = &sem.scopes[binding.scope];
    if scope.kind.is_class()
        || scope.get_all(old).nth(1).is_some()
        || sem.rebinding_scopes(id).is_some()
        || !sem.is_available_in_scope(name, binding.scope)
        || sem.has_builtin_binding_in_scope(name, binding.scope)
    {
        return false;
    }
    let index = checker.rename_index();
    if index.blocked || index.strings.iter().any(|s| s.contains(old)) {
        return false;
    }
    if let Some(&(count, single_range)) = index.idents.get(name)
        && (count > 1 || single_range != imported)
    {
        return false;
    }
    // Ruff treats deleted names as available, but a del using a different Unicode
    // spelling can still remove the renamed binding or shadow it at a reference.
    let deleted = |scope_id| {
        sem.scopes.ancestor_ids(scope_id).any(|sid| {
            sem.scopes[sid]
                .get_all(name)
                .any(|bid| matches!(sem.binding(bid).kind, BindingKind::Deletion))
        })
    };
    if deleted(binding.scope)
        || binding
            .references()
            .any(|r| deleted(sem.reference(r).scope_id()))
    {
        return false;
    }
    // Python mangles `__name` (without trailing `__`) inside class lexical scopes.
    let mangled = name.starts_with("__") && !name.ends_with("__");
    if mangled
        && binding.references().any(|r| {
            sem.scopes
                .ancestor_ids(sem.reference(r).scope_id())
                .any(|sid| matches!(sem.scopes[sid].kind, ScopeKind::Class(_)))
        })
    {
        return false;
    }
    let mut uses = index.idents.get(old).map_or(0, |&(count, _)| count);
    if !include_soft_keywords {
        uses -= index.soft_keywords.get(old).copied().unwrap_or_default();
    }
    uses == binding.references().count() + 1
}

pub(crate) const PYTHON_IMPORT_ALIAS_RULE_ID: &str = "python/import-alias";
pub(crate) const NUMPY_IMPORT_ALIAS_RULE_ID: &str = "numpy/numpy-import-alias";

pub(crate) fn import_aliases(stmt: &Stmt) -> Option<(&[Alias], Option<&str>)> {
    Some(match stmt {
        Stmt::Import(i) => (&i.names, None),
        Stmt::ImportFrom(i) => (
            &i.names,
            Some(if i.level == 0 {
                i.module.as_deref().unwrap_or_default()
            } else {
                ""
            }),
        ),
        _ => return None,
    })
}

pub(crate) fn is_conventional_import_alias(from: Option<&str>, name: &str, old: &str) -> bool {
    if let Some(module) = from {
        matches!(
            (module, name, old),
            ("matplotlib", "pyplot", "plt")
                | ("numpy", "typing", "npt")
                | ("plotly", "express", "px")
                | ("plotly", "graph_objects", "go")
                | ("plotly", "io", "pio")
                | ("hypothesis", "strategies", "st")
                | ("scipy", "special", "sc")
                | ("xml.etree", "ElementTree", "ET")
                | ("torch.nn", "functional", "F")
                | ("jax", "numpy", "jnp")
                | ("statsmodels", "api", "sm")
                | ("statsmodels.formula", "api", "smf")
                | ("polars", "selectors", "cs")
                | ("array_api_compat", "numpy", "xp")
        )
    } else {
        name == "numpy"
            || matches!(
                (name, old),
                ("pandas", "pd")
                    | ("polars", "pl")
                    | ("pyarrow", "pa")
                    | ("numpy.typing", "npt")
                    | ("altair", "alt")
                    | ("holoviews", "hv")
                    | ("panel", "pn")
                    | ("tkinter", "tk")
                    | ("polars.selectors", "cs")
                    | ("scipy", "sp")
                    | ("scipy.special", "sc")
                    | ("matplotlib", "mpl")
                    | ("matplotlib.pyplot", "plt")
                    | ("seaborn", "sns")
                    | ("plotly.express", "px")
                    | ("plotly.graph_objects", "go")
                    | ("plotly.io", "pio")
                    | ("cvxpy", "cp")
                    | ("lightgbm", "lgb")
                    | ("xgboost", "xgb")
                    | ("pymc", "pm")
                    | ("arviz", "az")
                    | ("pytensor.tensor", "pt")
                    | ("statsmodels.api", "sm")
                    | ("statsmodels.formula.api", "smf")
                    | ("category_encoders", "ce")
                    | ("hypothesis.strategies", "st")
                    | ("networkx", "nx")
                    | ("sqlalchemy", "sa")
                    | ("datetime", "dt")
                    | ("xml.etree.ElementTree", "ET")
                    | ("tensorflow", "tf")
                    | ("torch.nn", "nn")
                    | ("torch.nn.functional", "F")
                    | ("jax.numpy", "jnp")
            )
    }
}

/// The same eligible bindings drive both rename edits and import isolation. Compute them
/// once, since a fix may rely on a later alias in the same scope.
#[derive(Default)]
pub(crate) struct AliasRenames<'a> {
    bindings: FxHashSet<BindingId>,
    introduced: FxHashSet<(ScopeId, &'a str)>,
    numpy_scope: Option<ScopeId>,
}

impl<'a> AliasRenames<'a> {
    pub(crate) fn build(checker: &Checker<'a>) -> Self {
        let mut renames = Self::default();
        let python = checker.is_rule_id_enabled(Pack::Python, PYTHON_IMPORT_ALIAS_RULE_ID);
        let numpy = checker.is_rule_id_enabled(Pack::Numpy, NUMPY_IMPORT_ALIAS_RULE_ID);
        if !python && !numpy {
            return renames;
        }
        let sem = checker.semantic();
        let unique_numpy = numpy
            && sem
                .bindings
                .iter()
                .filter(|binding| {
                    binding
                        .as_any_import()
                        .is_some_and(|import| import.qualified_name().segments() == ["numpy"])
                })
                .nth(1)
                .is_none();
        for (id, binding) in sem.bindings.iter_enumerated() {
            if !binding.is_alias() {
                continue;
            }
            let Some((names, from)) = binding.statement(sem).and_then(import_aliases) else {
                continue;
            };
            let Some(alias) = names.get(names.partition_point(|a| a.end() < binding.end())) else {
                continue;
            };
            let Some(old) = &alias.asname else { continue };
            let name = alias.name.as_str();
            let head = old.as_str();
            if from.is_none() && name == "numpy" {
                if unique_numpy
                    && !matches!(head, "np" | "xp")
                    && rename_allowed(checker, id, head, "np", None, false)
                {
                    renames.numpy_scope = Some(binding.scope);
                    renames.bindings.insert(id);
                }
            } else if python
                && head != name
                && !name.contains('.')
                && !is_conventional_import_alias(from, name, head)
                && !checker
                    .indexer()
                    .comment_ranges()
                    .intersects(TextRange::new(alias.name.end(), alias.end()))
                && rename_allowed(checker, id, head, name, Some(alias.name.range()), true)
            {
                renames.introduced.insert((binding.scope, name));
                renames.bindings.insert(id);
            }
        }
        renames
    }

    pub(crate) fn edits(
        &self,
        checker: &Checker<'_>,
        old: &ruff_python_ast::Identifier,
        name: &str,
    ) -> Option<Vec<Edit>> {
        let sem = checker.semantic();
        let id = sem.current_scope().get(old.as_str())?;
        let binding = sem.binding(id);
        if binding.range() != old.range() || !self.bindings.contains(&id) {
            return None;
        }
        Some(
            binding
                .references()
                .map(|r| Edit::range_replacement(name.to_owned(), sem.reference(r).range()))
                .collect(),
        )
    }

    fn reuses_alias(&self, checker: &Checker<'_>, head: &str) -> bool {
        checker
            .semantic()
            .lookup_symbol(head)
            .binding_id()
            .is_some_and(|id| self.bindings.contains(&id))
    }
}

fn insert_if_safe(
    checker: &Checker<'_>,
    module: &str,
    bound_name: &str,
    offset: TextSize,
    exec_scope: ScopeId,
    build_edit: impl FnOnce() -> Option<Edit>,
) -> Option<ImportEdit> {
    let semantic = checker.semantic();
    if !semantic.is_available(bound_name)
        || has_class_scope_name_collision(semantic, bound_name)
        || is_shadowed_by_unbound_binding(checker, bound_name, offset, exec_scope, None)
        || checker.externally_rebound(ScopeId::global(), bound_name)
    {
        return None;
    }
    let renames = checker.alias_renames();
    let mut isolation = IsolationLevel::NonOverlapping;
    for scope in semantic.scopes.ancestor_ids(semantic.scope_id) {
        if renames.introduced.contains(&(scope, bound_name)) {
            isolation = IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP);
        }
        if bound_name == "np" && renames.numpy_scope == Some(scope) {
            // A later function-local rename makes earlier uses unbound. At module
            // scope, isolate the insertion so safe-only fixes can still proceed.
            if !scope.is_global() || module != "numpy" {
                return None;
            }
            isolation = IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP);
        }
    }
    let edit = build_edit().filter(|edit| edit.start() <= offset)?;
    // Isolate only a rename actually offered by the module rule. Safe-only runs
    // and suppressed private names can still use the import.
    if let Some(&range) = checker.module_private_renames.get(bound_name) {
        checker
            .isolated_edits
            .borrow_mut()
            .insert(Edit::range_replacement(bound_name.to_owned(), range));
        isolation = IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP);
    }
    Some(ImportEdit {
        edit: Some(edit),
        isolation,
    })
}

fn has_live_star_import(checker: &Checker<'_>) -> bool {
    checker.semantic().current_scopes().any(|scope| {
        scope.uses_star_imports()
            && !(matches!(scope.kind, ScopeKind::Module) && has_only_dead_star_imports(checker))
    })
}

pub(crate) fn is_unconditional_in_scope(
    checker: &Checker<'_>,
    scope: ScopeId,
    stmt: &Stmt,
) -> bool {
    let body = match &checker.semantic().scopes[scope].kind {
        ScopeKind::Module => checker.module_body(),
        ScopeKind::Function(f) => &f.body,
        ScopeKind::Class(c) => &c.body,
        _ => return false,
    };
    body.binary_search_by_key(&stmt.start(), Ranged::start)
        .is_ok_and(|idx| body[idx].range() == stmt.range())
}

#[derive(Clone, Copy)]
enum ImportBindingKind {
    Direct,
    Submodule,
}

pub(crate) fn has_class_scope_name_collision(semantic: &SemanticModel<'_>, name: &str) -> bool {
    // Inside any class lexical scope (class body, methods, lambdas, comprehensions, nested
    // classes), conservatively reject private (`__foo`), dunder (`__class__`, `__firstlineno__`),
    // and potentially mangled (`_Class__foo`) aliases so name mangling or implicit class
    // attributes/cells cannot shadow or capture them.
    name.starts_with('_')
        && name.contains("__")
        && semantic
            .scopes
            .ancestor_ids(semantic.scope_id)
            .any(|sid| matches!(semantic.scopes[sid].kind, ScopeKind::Class(_)))
}

fn has_mangled_nonlocal_hazard(checker: &Checker<'_>, scope: ScopeId, name: &str) -> bool {
    let ScopeKind::Function(func) = checker.semantic().scopes[scope].kind else {
        return false;
    };
    name.starts_with('_')
        && !name.ends_with("__")
        && name[1..].contains("__")
        && checker
            .tokens()
            .in_range(func.range())
            .iter()
            .any(|token| token.kind() == TokenKind::Nonlocal)
}

fn is_valid_import_binding(
    checker: &Checker<'_>,
    name: &str,
    offset: TextSize,
    exec_scope: ScopeId,
    expected_kind: ImportBindingKind,
    matches_segments: impl Fn(&[&str]) -> bool,
) -> bool {
    let semantic = checker.semantic();
    if has_class_scope_name_collision(semantic, name) {
        return false;
    }
    let Some(id) = semantic.lookup_symbol(name).binding_id() else {
        return false;
    };
    let scope = semantic.binding(id).scope;
    if is_shadowed_by_unbound_binding(checker, name, offset, exec_scope, Some(scope))
        || (scope.is_global() && checker.externally_rebound(scope, name))
        || has_mangled_nonlocal_hazard(checker, scope, name)
    {
        return false;
    }
    let mut has_earlier = false;
    for id in semantic.scopes[scope].get_all(name) {
        let binding = semantic.binding(id);
        let kind_ok = match expected_kind {
            ImportBindingKind::Direct => !matches!(binding.kind, BindingKind::SubmoduleImport(_)),
            ImportBindingKind::Submodule => matches!(binding.kind, BindingKind::SubmoduleImport(_)),
        };
        let source_head_matches = checker
            .slice(binding.range())
            .split('.')
            .next()
            .map(str::trim)
            == Some(name);
        if !kind_ok
            || !source_head_matches
            || semantic.rebinding_scopes(id).is_some()
            || !binding
                .statement(semantic)
                .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
            || !binding
                .as_any_import()
                .is_some_and(|import| matches_segments(import.qualified_name().segments()))
        {
            return false;
        }
        if binding.start() <= offset {
            has_earlier = true;
        }
    }
    has_earlier
}

/// Withhold edits for comments touching the range or continuations on its lines.
pub(crate) fn has_comment_or_continuation(checker: &Checker<'_>, range: TextRange) -> bool {
    checker.indexer().comment_ranges().intersects(range)
        || has_continuation_on_range_lines(checker, range)
}

/// Returns `true` if any backslash line continuation starts on or after the physical line of
/// `range.start()` and before `range.end()`.
fn has_continuation_on_range_lines(checker: &Checker<'_>, range: TextRange) -> bool {
    let starts = checker.indexer().continuation_line_starts();
    if starts.is_empty() {
        return false;
    }
    let locator = checker.locator();
    let start_line_offset = locator.line_start(locator.line_index(range.start()), checker.source());
    continuation_on_range_lines(starts, range, start_line_offset)
}

fn continuation_on_range_lines(
    starts: &[TextSize],
    range: TextRange,
    start_line_offset: TextSize,
) -> bool {
    let idx = starts.partition_point(|&start| start < start_line_offset);
    starts.get(idx).is_some_and(|&start| start < range.end())
}

#[cfg(test)]
mod tests {
    use ruff_python_ast::{Expr, Stmt};
    use ruff_python_parser::parse_module;

    use super::*;

    fn try_remove(src: &str, kw_name: &str) -> Option<String> {
        let parsed = parse_module(src).expect("valid python");
        let Stmt::Expr(expr_stmt) = &parsed.suite()[0] else {
            panic!("expected expr stmt");
        };
        let Expr::Call(call) = expr_stmt.value.as_ref() else {
            panic!("expected call");
        };
        let kw = call.arguments.find_keyword(kw_name)?;
        let edit = remove_keyword_argument(&call.arguments, kw, parsed.tokens(), src)?;
        let mut out = src.to_string();
        out.replace_range(
            usize::from(edit.start())..usize::from(edit.end()),
            edit.content().unwrap_or(""),
        );
        assert!(parse_module(&out).is_ok(), "invalid python produced: {out}");
        Some(out)
    }

    #[test]
    fn removes_trailing_keyword_argument() {
        assert_eq!(
            try_remove("res.forecast(horizon=3, reindex=False)", "reindex").as_deref(),
            Some("res.forecast(horizon=3)")
        );
    }

    #[test]
    fn removes_leading_keyword_argument() {
        assert_eq!(
            try_remove("res.forecast(reindex=False, horizon=3)", "reindex").as_deref(),
            Some("res.forecast(horizon=3)")
        );
    }

    #[test]
    fn removes_middle_keyword_argument() {
        assert_eq!(
            try_remove("res.forecast(a=1, reindex=False, horizon=3)", "reindex").as_deref(),
            Some("res.forecast(a=1, horizon=3)")
        );
    }

    #[test]
    fn removes_sole_keyword_argument() {
        assert_eq!(
            try_remove("res.forecast(reindex=False)", "reindex").as_deref(),
            Some("res.forecast()")
        );
    }

    #[test]
    fn removes_multiline_leading_keyword_with_comma_on_next_line() {
        let src = "res.forecast(\n    reindex=False\n    , horizon=3\n)";
        let fixed = try_remove(src, "reindex").expect("should cleanly remove");
        assert_eq!(fixed, "res.forecast(\n    horizon=3\n)");
    }

    #[test]
    fn declines_edit_when_comments_would_be_dropped_or_comma_left_dangling() {
        let with_comment_comma = "res.forecast(horizon=3,  # steps,\n    reindex=False)";
        assert!(try_remove(with_comment_comma, "reindex").is_none());

        let with_trailing_comment =
            "res.forecast(\n    reindex=False  # intentional\n    , horizon=3\n)";
        assert!(try_remove(with_trailing_comment, "reindex").is_none());

        let with_inner_comment = "res.forecast(reindex=(\n    # preserve\n    False\n))";
        assert!(try_remove(with_inner_comment, "reindex").is_none());

        let sole_with_comment_comma = "res.forecast(reindex=False  # default\n,)";
        assert!(try_remove(sole_with_comment_comma, "reindex").is_none());
    }

    fn apply_single_edit(src: &str, edit: &Edit) -> String {
        let mut out = src.to_string();
        out.replace_range(
            usize::from(edit.start())..usize::from(edit.end()),
            edit.content().unwrap_or(""),
        );
        assert!(parse_module(&out).is_ok(), "invalid python produced: {out}");
        out
    }

    #[test]
    fn import_helpers_insert_after_docstring_and_extend_existing_from_imports() {
        // Verify ensure_import inserts after docstring and skips when already imported.
        let src = "\"\"\"Doc.\"\"\"\nimport os\n\nx = 1\n";
        let parsed = parse_module(src).expect("valid");
        let stylist = ruff_python_codegen::Stylist::from_tokens(parsed.tokens(), src);
        let ins = Insertion::end_of_statement(&parsed.suite()[1], src, &stylist)
            .into_edit("import numpy as np");
        let out = apply_single_edit(src, &ins);
        assert_eq!(
            out,
            "\"\"\"Doc.\"\"\"\nimport os\nimport numpy as np\n\nx = 1\n"
        );

        // Verify existing_import extends `from collections import Counter`.
        let from_src = "from collections import Counter\nx = Counter()\n";
        let parsed2 = parse_module(from_src).expect("valid");
        let ins2 = Insertion::existing_import(&parsed2.suite()[0], parsed2.tokens())
            .expect("existing import")
            .into_edit("defaultdict");
        let out2 = apply_single_edit(from_src, &ins2);
        assert_eq!(
            out2,
            "from collections import Counter, defaultdict\nx = Counter()\n"
        );
    }

    fn check_rules(src: &str, selectors: &[&str]) -> Vec<crate::diagnostic::Diagnostic> {
        use crate::registry::RuleSet;
        use std::path::Path;

        let list: Vec<String> = selectors.iter().map(|s| (*s).to_string()).collect();
        let rules = RuleSet::from_selectors(&list, &[]).expect("valid selectors");
        let parsed = parse_module(src).expect("valid python");
        Checker::check_module(
            parsed.syntax(),
            parsed.tokens(),
            src,
            Path::new("example.py"),
            &rules,
        )
    }

    fn check_single_rule(src: &str, selector: &str) -> Vec<crate::diagnostic::Diagnostic> {
        check_rules(src, &[selector])
    }

    #[test]
    fn resolve_or_import_guards_imports_and_insertions_after_offset() {
        use crate::diagnostic::apply_fixes;

        // 1. Eager module scope: `import numpy as np` after `scipy.array` must be withheld.
        let later_import = "import scipy\nx = scipy.array([1, 2])\nimport numpy as np\n";
        let diags = check_single_rule(later_import, "scipy/removed-in-scipy");
        assert_eq!(diags.len(), 1);
        assert!(diags[0].fix.is_none());

        // 2. Same-line `import scipy; x = scipy.array([1, 2])` inserts before `x =` (`edit.start() <= offset`).
        let same_line_module = "import scipy; x = scipy.array([1, 2])\n";
        let diags_same = check_single_rule(same_line_module, "scipy/removed-in-scipy");
        assert_eq!(diags_same.len(), 1);
        let (fixed_same, applied_same) = apply_fixes(same_line_module, &diags_same, false);
        assert_eq!(applied_same, 1);
        let import_pos = fixed_same.find("import numpy as np").expect("inserted");
        let call_pos = fixed_same.find("np.array").expect("rewritten");
        assert!(import_pos < call_pos, "{fixed_same}");

        // 3. Matching `from` imports on both sides of a call extend the earlier one; when only
        // a later `from` import exists, extending it would land after `offset` and is withheld.
        let both_sides_from = "\
import numpy as np
import sklearn
from sklearn.metrics import f1_score

def evaluate(y_true, y_pred):
    return np.mean(y_true == y_pred)

from sklearn.metrics import recall_score
";
        let diags_both = check_single_rule(both_sides_from, "sklearn/manual-accuracy");
        assert_eq!(diags_both.len(), 1);
        let (fixed_both, applied_both) = apply_fixes(both_sides_from, &diags_both, true);
        assert_eq!(applied_both, 1);
        assert!(
            fixed_both.contains("from sklearn.metrics import f1_score, accuracy_score"),
            "{fixed_both}"
        );

        let only_later_from = "\
import numpy as np
import sklearn

class Eval:
    acc = np.mean(y_true == y_pred)

from sklearn.metrics import f1_score
";
        let diags_only_later = check_single_rule(only_later_from, "sklearn/manual-accuracy");
        assert_eq!(diags_only_later.len(), 1);
        assert!(diags_only_later[0].fix.is_none());

        let fn_later_from = "\
import numpy as np
import sklearn

def evaluate(y_true, y_pred):
    return np.mean(y_true == y_pred)

from sklearn.metrics import f1_score
";
        let diags_fn_later_from = check_single_rule(fn_later_from, "sklearn/manual-accuracy");
        assert_eq!(diags_fn_later_from.len(), 1);
        assert!(diags_fn_later_from[0].fix.is_none());

        // 4. Function body: inserting `import numpy as np` after `import scipy` (before `def f`),
        // and reusing an earlier `import numpy as np` even when an identical import appears later.
        let lazy_fn = "import scipy\ndef f():\n    return scipy.array([1, 2])\n";
        let diags_fn = check_single_rule(lazy_fn, "scipy/removed-in-scipy");
        assert_eq!(diags_fn.len(), 1);
        let (fixed, applied) = apply_fixes(lazy_fn, &diags_fn, true);
        assert_eq!(applied, 1);
        assert!(fixed.contains("import numpy as np"), "{fixed}");
        assert!(fixed.contains("return np.array([1, 2])"), "{fixed}");

        let dup_numpy = "\
import numpy as np
import scipy
def f():
    return scipy.array([1])
import numpy as np
";
        let diags_dup = check_single_rule(dup_numpy, "scipy/removed-in-scipy");
        assert_eq!(diags_dup.len(), 1);
        let (fixed_dup, applied_dup) = apply_fixes(dup_numpy, &diags_dup, false);
        assert_eq!(applied_dup, 1);
        assert!(fixed_dup.contains("return np.array([1])"), "{fixed_dup}");

        // 5. Function called before a later module-level `import numpy`: reject the later `numpy`
        // binding and insert `import numpy as np` in the leading import block instead.
        let fn_before_later_numpy = "\
import scipy
def f():
    return scipy.array([1])
result = f()
import numpy
";
        let diags_fn_later = check_single_rule(fn_before_later_numpy, "scipy/removed-in-scipy");
        assert_eq!(diags_fn_later.len(), 1);
        let (fixed_fn_later, applied_fn_later) =
            apply_fixes(fn_before_later_numpy, &diags_fn_later, false);
        assert_eq!(applied_fn_later, 1);
        assert!(
            fixed_fn_later.contains("import numpy as np"),
            "{fixed_fn_later}"
        );
        assert!(
            fixed_fn_later.contains("return np.array([1])"),
            "{fixed_fn_later}"
        );

        // 6. Conditional local `np` plus a later module-level `import numpy` must withhold the
        // NumPy fix instead of falling back to the unexecuted later `numpy` import.
        let cond_np_later_numpy = "\
from numpy import arange
def f(x):
    if x.size:
        import numpy as np
        return len(x[x > 0])
result = f(arange(5))
import numpy
";
        let diags_cond = check_single_rule(cond_np_later_numpy, "numpy/count-nonzero");
        assert_eq!(diags_cond.len(), 1);
        assert!(diags_cond[0].fix.is_none());
    }

    #[test]
    fn resolve_or_import_guards_global_and_destructured_delete() {
        // Global declaration in another function can overwrite a newly inserted module import.
        let global_rebind = "\
import scipy

def initialize():
    global np
    np = 0

def f():
    return scipy.array([1])

import numpy
initialize()
result = f()
";
        let diags_global = check_single_rule(global_rebind, "scipy/removed-in-scipy");
        assert_eq!(diags_global.len(), 1);
        assert!(diags_global[0].fix.is_none());

        // Class-level `global np` before `import numpy as np` also withholds reuse.
        let class_global_before_import = "\
import scipy

class Setup:
    global np
    np = 0

import numpy as np

def f():
    return scipy.array([1])
";
        let diags_cls_global =
            check_single_rule(class_global_before_import, "scipy/removed-in-scipy");
        assert_eq!(diags_cls_global.len(), 1);
        assert!(diags_cls_global[0].fix.is_none());

        // Module-level `global` declarations (including inside compound statements) must withhold
        // both `from` import extensions and new module imports to avoid SyntaxError.
        let module_global_from = "\
import numpy as np
from sklearn.metrics import f1_score
acc = np.mean(y_true == y_pred)
global accuracy_score
from sklearn.metrics import recall_score
";
        let diags_mod_global_from =
            check_single_rule(module_global_from, "sklearn/manual-accuracy");
        assert_eq!(diags_mod_global_from.len(), 1);
        assert!(diags_mod_global_from[0].fix.is_none());

        let module_global_if = "\
import scipy
x = scipy.array([1])
if True:
    global np
";
        let diags_mod_global_if = check_single_rule(module_global_if, "scipy/removed-in-scipy");
        assert_eq!(diags_mod_global_if.len(), 1);
        assert!(diags_mod_global_if[0].fix.is_none());

        // Destructured `del (np, x)` makes `np` local in Python (UnboundLocalError on both
        // new insertion and reuse of an earlier outer `np` import).
        let del_tuple_insert = "\
import scipy

def f(flag=False):
    if flag:
        del (np, x)
    return scipy.array([1])

import numpy
result = f()
";
        let diags_del_ins = check_single_rule(del_tuple_insert, "scipy/removed-in-scipy");
        assert_eq!(diags_del_ins.len(), 1);
        assert!(diags_del_ins[0].fix.is_none());

        let del_tuple_reuse = "\
import numpy as np
import scipy

def f(flag=False):
    if flag:
        del (np, x)
    return scipy.array([1])
";
        let diags_del_reuse = check_single_rule(del_tuple_reuse, "scipy/removed-in-scipy");
        assert_eq!(diags_del_reuse.len(), 1);
        assert!(diags_del_reuse[0].fix.is_none());

        let nested = "import scipy\nimport numpy as np\ndef f(flag):\n    if flag: del [x, (np, y)]\n    return scipy.array([1])\n";
        let diags = check_single_rule(nested, "scipy/removed-in-scipy");
        assert_eq!(diags.len(), 1);
        assert!(diags[0].fix.is_none());

        // Leading UTF-8 BOM must not affect declaration and deletion guards.
        let bom_global = "\u{feff}global np\nimport scipy\nx = scipy.array([1])\n";
        let diags_bom_global = check_single_rule(bom_global, "scipy/removed-in-scipy");
        assert_eq!(diags_bom_global.len(), 1);
        assert!(diags_bom_global[0].fix.is_none());

        let bom_del = "\u{feff}del (np, x)\nimport scipy\nx = scipy.array([1])\n";
        let diags_bom_del = check_single_rule(bom_del, "scipy/removed-in-scipy");
        assert_eq!(diags_bom_del.len(), 1);
        assert!(diags_bom_del[0].fix.is_none());
    }

    #[test]
    fn resolve_or_import_guards_name_mangling_submodule_mix_and_nfkc_aliases() {
        use crate::diagnostic::apply_fixes;

        // Private alias `__pd` is name-mangled inside a class lexical scope (`_C__pd`); fall
        // back to inserting `import pandas as pd` instead of emitting `__pd.IndexSlice`.
        let mangled_alias = "\
import pandas as __pd
class C:
    rows = df.loc[(\"a\", slice(None), 1), :]
";
        let diags_mangled = check_single_rule(mangled_alias, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_mangled.len(), 1);
        let (fixed_mangled, applied_mangled) = apply_fixes(mangled_alias, &diags_mangled, false);
        assert_eq!(applied_mangled, 1);
        assert!(
            fixed_mangled.contains("import pandas as pd"),
            "{fixed_mangled}"
        );
        assert!(
            fixed_mangled.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_mangled}"
        );

        // Class-body private binding `__pd = None` mangles to `_C__pd`, shadowing an outer
        // `_C__pd` alias; implicit class dunders like `__firstlineno__` also shadow outer aliases.
        let mangled_shadow = "\
import pandas as _C__pd
class C:
    __pd = None
    rows = df.loc[(\"a\", slice(None), 1), :]
";
        let diags_mshadow = check_single_rule(mangled_shadow, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_mshadow.len(), 1);
        let (fixed_mshadow, applied_mshadow) = apply_fixes(mangled_shadow, &diags_mshadow, false);
        assert_eq!(applied_mshadow, 1);
        assert!(
            fixed_mshadow.contains("import pandas as pd"),
            "{fixed_mshadow}"
        );
        assert!(
            fixed_mshadow.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_mshadow}"
        );

        let implicit_dunder = "\
import pandas as __firstlineno__
class C:
    rows = df.loc[(\"a\", slice(None), 1), :]
";
        let diags_dunder = check_single_rule(implicit_dunder, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_dunder.len(), 1);
        let (fixed_dunder, applied_dunder) = apply_fixes(implicit_dunder, &diags_dunder, false);
        assert_eq!(applied_dunder, 1);
        assert!(
            fixed_dunder.contains("import pandas as pd"),
            "{fixed_dunder}"
        );
        assert!(
            fixed_dunder.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_dunder}"
        );

        // Mixing `import plotly.express` (SubmoduleImport) with `import plotly.express as plotly`
        // (direct Import) must not reuse `plotly.scatter`; fall back to `import plotly.express as px`.
        let mixed_submodule = "\
import pandas as pd
import matplotlib.pyplot as plt
import plotly.express
chart = plt.scatter(df[\"a\"], df[\"b\"])
import plotly.express as plotly
";
        let diags_mix = check_single_rule(mixed_submodule, "pandas/matplotlib-on-frame");
        assert_eq!(diags_mix.len(), 1);
        let (fixed_mix, applied_mix) = apply_fixes(mixed_submodule, &diags_mix, true);
        assert_eq!(applied_mix, 1);
        assert!(
            fixed_mix.contains("import plotly.express as px"),
            "{fixed_mix}"
        );
        assert!(fixed_mix.contains("px.scatter("), "{fixed_mix}");

        // Non-NFKC Unicode alias normalizing to a keyword (`ｃｌａｓｓ` -> `class`) must not be
        // reused as `class.IndexSlice`; fall back to `import pandas as pd`.
        let nfkc_keyword = "\
import pandas as \u{ff43}\u{ff4c}\u{ff41}\u{ff53}\u{ff53}
rows = df.loc[(\"a\", slice(None), 1), :]
";
        let diags_nfkc = check_single_rule(nfkc_keyword, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_nfkc.len(), 1);
        let (fixed_nfkc, applied_nfkc) = apply_fixes(nfkc_keyword, &diags_nfkc, false);
        assert_eq!(applied_nfkc, 1);
        assert!(fixed_nfkc.contains("import pandas as pd"), "{fixed_nfkc}");
        assert!(
            fixed_nfkc.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_nfkc}"
        );
        assert!(parse_module(&fixed_nfkc).is_ok(), "{fixed_nfkc}");
    }

    #[test]
    fn resolve_or_import_guards_method_and_nonlocal_mangling() {
        use crate::diagnostic::apply_fixes;

        // Method-level mangled parameters (`__pd`), implicit `__class__` cells, and class-scoped
        // `global __pd` mutating module `_C__pd` must fall back to `import pandas as pd`.
        let method_mangled_param = "\
import pandas as _C__pd
class C:
    def f(self, __pd):
        return df.loc[(\"a\", slice(None), 1), :]
";
        let diags_mparam = check_single_rule(method_mangled_param, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_mparam.len(), 1);
        let (fixed_mparam, applied_mparam) =
            apply_fixes(method_mangled_param, &diags_mparam, false);
        assert_eq!(applied_mparam, 1);
        assert!(
            fixed_mparam.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_mparam}"
        );

        let method_implicit_class = "\
import pandas as __class__
class C:
    def f(self):
        return df.loc[(\"a\", slice(None), 1), :]
";
        let diags_mcls = check_single_rule(method_implicit_class, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_mcls.len(), 1);
        let (fixed_mcls, applied_mcls) = apply_fixes(method_implicit_class, &diags_mcls, false);
        assert_eq!(applied_mcls, 1);
        assert!(
            fixed_mcls.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_mcls}"
        );

        let global_mangled_rebind = "\
import pandas as _C__pd
class C:
    def f(self):
        global __pd
        __pd = None
C().f()
rows = df.loc[(\"a\", slice(None), 1), :]
";
        let diags_gm = check_single_rule(global_mangled_rebind, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_gm.len(), 1);
        let (fixed_gm, applied_gm) = apply_fixes(global_mangled_rebind, &diags_gm, false);
        assert_eq!(applied_gm, 1);
        assert!(
            fixed_gm.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_gm}"
        );

        let nonlocal_mangled_rebind = "\
def f(df):
    import pandas as _C__pd
    class C:
        def g(self):
            nonlocal __pd
            __pd = None
    C().g()
    return df.loc[(\"a\", slice(None), 1), :]
";
        let diags_nl = check_single_rule(nonlocal_mangled_rebind, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_nl.len(), 1);
        let (fixed_nl, applied_nl) = apply_fixes(nonlocal_mangled_rebind, &diags_nl, false);
        assert_eq!(applied_nl, 1);
        assert!(
            fixed_nl.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_nl}"
        );
    }

    #[test]
    fn resolve_or_import_guards_outer_class_and_canonical_alias_order() {
        use crate::diagnostic::apply_fixes;

        // Outer class's `from pandas import IndexSlice as pd` is not visible inside `Inner`;
        // `Inner` resolves module-level `import pandas as pd` and emits `pd.IndexSlice` (not
        // bare `pd[...]`), just like when `Outer` has an identical `import pandas as pd`.
        let outer_class_member_alias = "\
import pandas as pd
class Outer:
    from pandas import IndexSlice as pd
    class Inner:
        rows = df.loc[(\"a\", slice(None), 1), :]
";
        let diags_outer =
            check_single_rule(outer_class_member_alias, "pandas/tuple-slice-on-levels");
        assert_eq!(diags_outer.len(), 1);
        let (fixed_outer, applied_outer) =
            apply_fixes(outer_class_member_alias, &diags_outer, false);
        assert_eq!(applied_outer, 1);
        assert!(
            fixed_outer.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_outer}"
        );

        let outer_class_same_module_import = "\
import pandas as pd
class Outer:
    import pandas as pd
    class Inner:
        rows = df.loc[(\"a\", slice(None), 1), :]
";
        let diags_outer_ok = check_single_rule(
            outer_class_same_module_import,
            "pandas/tuple-slice-on-levels",
        );
        assert_eq!(diags_outer_ok.len(), 1);
        let (fixed_outer_ok, applied_outer_ok) =
            apply_fixes(outer_class_same_module_import, &diags_outer_ok, false);
        assert_eq!(applied_outer_ok, 1);
        assert!(
            fixed_outer_ok.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_outer_ok}"
        );

        // Non-canonical member alias alongside canonical `import pandas as pd` still reuses `pd`.
        let canonical_pd_with_member_alias = "\
import pandas as pd
from pandas import isna as missing
import numpy as np
x = np.arange(10) == np.nan
";
        let diags_canon =
            check_single_rule(canonical_pd_with_member_alias, "pandas/compare-to-missing");
        assert_eq!(diags_canon.len(), 1);
        let (fixed_canon, applied_canon) =
            apply_fixes(canonical_pd_with_member_alias, &diags_canon, true);
        assert_eq!(applied_canon, 1);
        assert!(fixed_canon.contains("pd.isna("), "{fixed_canon}");
    }

    #[test]
    fn resolve_or_import_guards_concurrent_insertion_renames() {
        use crate::diagnostic::apply_fixes;

        // 1. Safe `python/import-alias` unaliasing `from helper import pd as other` in a function
        // would shadow a newly inserted `pd`; withhold the pandas fix while import-alias applies.
        let safe_shadow_src = "\
def f(df):
    from helper import pd as other
    return df.loc[(\"a\", slice(None), 1), :]
import pandas
";
        let diags_safe = check_rules(
            safe_shadow_src,
            &["pandas/tuple-slice-on-levels", "python/import-alias"],
        );
        let (fixed_safe, applied_safe) = apply_fixes(safe_shadow_src, &diags_safe, false);
        assert_eq!(applied_safe, 1, "{fixed_safe}");
        assert!(
            fixed_safe.contains("from helper import pd\n"),
            "{fixed_safe}"
        );
        assert!(!fixed_safe.contains("pd.IndexSlice"), "{fixed_safe}");

        // Class-scoped aliased imports are never renamed by `python/import-alias`, so do not block.
        let class_alias_src = "\
class C:
    from helper import pd as other
    rows = df.loc[(\"a\", slice(None), 1), :]
import pandas
";
        let diags_cls_alias = check_rules(
            class_alias_src,
            &["pandas/tuple-slice-on-levels", "python/import-alias"],
        );
        let (fixed_cls_alias, applied_cls_alias) =
            apply_fixes(class_alias_src, &diags_cls_alias, false);
        assert_eq!(applied_cls_alias, 1, "{fixed_cls_alias}");
        assert!(
            fixed_cls_alias.contains("pd.IndexSlice[\"a\", :, 1]"),
            "{fixed_cls_alias}"
        );

        // 2. Safe `numpy/numpy-import-alias` renaming a later local `import numpy as num` to `np`
        // would cause UnboundLocalError if `scipy` inserted a module-level `import numpy as np`.
        let local_np_alias = "\
import scipy

def f():
    x = scipy.array([1])
    import numpy as num
    return x, num
";
        let diags_np_local = check_rules(
            local_np_alias,
            &["scipy/removed-in-scipy", "numpy/numpy-import-alias"],
        );
        let (fixed_np_local, applied_np_local) =
            apply_fixes(local_np_alias, &diags_np_local, false);
        assert_eq!(applied_np_local, 1, "{fixed_np_local}");
        assert!(
            fixed_np_local.contains("import numpy as np"),
            "{fixed_np_local}"
        );
        assert!(!fixed_np_local.contains("np.array"), "{fixed_np_local}");

        // 3. `python/module-private-name` renaming `_np = 1` to `np = 1` would overwrite a newly
        // inserted module-level `import numpy as np`.
        let private_np_src = "\
import scipy

_np = 1
def f():
    return scipy.array([1])
import numpy
print(f())
";
        let diags_priv = check_rules(
            private_np_src,
            &["scipy/removed-in-scipy", "python/module-private-name"],
        );
        let (fixed_priv, applied_priv) = apply_fixes(private_np_src, &diags_priv, true);
        assert_eq!(applied_priv, 1, "{fixed_priv}");
        assert!(fixed_priv.contains("\nnp = 1\n"), "{fixed_priv}");
        assert!(!fixed_priv.contains("np.array"), "{fixed_priv}");

        // 4. Module-level `import numpy as onp` (same module; Unsafe rename), `import numpy as _np`
        // (imports are not renamed by `module-private-name`), and f-string-refused local renames
        // must NOT block valid Safe SciPy fixes.
        let module_onp_src = "\
import scipy
import numpy as onp

y = scipy.array([1])
z = onp.arange(3)
";
        let (fixed_onp, applied_onp) = apply_fixes(
            module_onp_src,
            &check_rules(
                module_onp_src,
                &["scipy/removed-in-scipy", "numpy/numpy-import-alias"],
            ),
            false,
        );
        assert_eq!(applied_onp, 1, "{fixed_onp}");
        assert!(fixed_onp.contains("import numpy as np"), "{fixed_onp}");
        assert!(fixed_onp.contains("y = np.array([1])"), "{fixed_onp}");

        let import_private_np = "import scipy\nimport numpy as _np\nx = scipy.array([1])\n";
        let (fixed_imp_priv, applied_imp_priv) = apply_fixes(
            import_private_np,
            &check_rules(
                import_private_np,
                &["scipy/removed-in-scipy", "python/module-private-name"],
            ),
            false,
        );
        assert_eq!(applied_imp_priv, 1, "{fixed_imp_priv}");
        assert!(
            fixed_imp_priv.contains("x = np.array([1])"),
            "{fixed_imp_priv}"
        );

        let local_fstr_np = "\
import scipy
def f():
    x = scipy.array([1])
    import numpy as num
    print(f\"{num}\")
    return x
";
        let (fixed_lf, applied_lf) = apply_fixes(
            local_fstr_np,
            &check_rules(
                local_fstr_np,
                &["scipy/removed-in-scipy", "numpy/numpy-import-alias"],
            ),
            false,
        );
        assert_eq!(applied_lf, 1, "{fixed_lf}");
        assert!(fixed_lf.contains("x = np.array([1])"), "{fixed_lf}");
    }

    #[test]
    fn resolve_or_import_guards_concurrent_alias_reuse_renames() {
        use crate::diagnostic::apply_fixes;

        // 1. `pandas/tuple-slice-on-levels` preserves Safe-only fixes on `import pandas as p`
        // (it already isolates via IMPORT_ALIAS_ISOLATION_GROUP when unsafe fixes run).
        let safe_p_src = "import pandas as p\nx = df.loc[(\"a\", slice(None), 1), :]\n";
        let (fixed_safe_p, applied_safe_p) = apply_fixes(
            safe_p_src,
            &check_rules(
                safe_p_src,
                &["pandas/tuple-slice-on-levels", "python/import-alias"],
            ),
            false,
        );
        assert_eq!(applied_safe_p, 1, "{fixed_safe_p}");
        assert!(
            fixed_safe_p.contains("p.IndexSlice[\"a\", :, 1]"),
            "{fixed_safe_p}"
        );

        // 2. Dotted imports (`import plotly.express as pex`) and refused renames (`f"{p}"`) are
        // not renamed by `python/import-alias`, so fixes remain available.
        let dotted_pex = "\
import pandas as pd
import matplotlib.pyplot as plt
import plotly.express as pex
chart = plt.scatter(df[\"a\"], df[\"b\"])
";
        let (fixed_pex, applied_pex) = apply_fixes(
            dotted_pex,
            &check_rules(
                dotted_pex,
                &["pandas/matplotlib-on-frame", "python/import-alias"],
            ),
            true,
        );
        assert_eq!(applied_pex, 1, "{fixed_pex}");
        assert!(fixed_pex.contains("pex.scatter("), "{fixed_pex}");

        let fstring_p =
            "import pandas as p\nimport numpy as np\nmsg = f\"{p}\"\nx = np.arange(10) == np.nan\n";
        let (fixed_fstr, applied_fstr) = apply_fixes(
            fstring_p,
            &check_rules(
                fstring_p,
                &["pandas/compare-to-missing", "python/import-alias"],
            ),
            true,
        );
        assert_eq!(applied_fstr, 1, "{fixed_fstr}");
        assert!(fixed_fstr.contains("p.isna("), "{fixed_fstr}");

        // 3. Active concurrent renames (`from pandas import isna as missing`, `import pandas as p`,
        // `import numpy as num`, soft-keyword `import numpy as match`, and fullwidth
        // `import ｎumpy as numpy`) never leave undefined aliases.
        let missing_src =
            "from pandas import isna as missing\nimport numpy as np\nx = np.arange(10) == np.nan\n";
        let (fixed_m, applied_m) = apply_fixes(
            missing_src,
            &check_rules(
                missing_src,
                &["pandas/compare-to-missing", "python/import-alias"],
            ),
            true,
        );
        assert_eq!(applied_m, 2, "{fixed_m}");
        assert!(!fixed_m.contains("missing("), "{fixed_m}");
        assert!(fixed_m.contains("pd.isna("), "{fixed_m}");

        let two_pass_cases: &[(&str, &[&str], bool, &str, &str)] = &[
            (
                "import pandas as p\nimport numpy as np\nx = np.arange(10) == np.nan\n",
                &["pandas/compare-to-missing", "python/import-alias"],
                true,
                "p.isna(",
                "pandas.isna(",
            ),
            (
                "import pandas as pd\nimport numpy as num\nimport math\ns = df[\"x\"].map(math.sqrt)\n",
                &["pandas/apply-math-function", "numpy/numpy-import-alias"],
                true,
                "num.sqrt(",
                "np.sqrt(",
            ),
            (
                "import pandas as pd\nimport numpy as match\nimport math\ndef f(df):\n    match len(df):\n        case _:\n            return df[\"x\"].map(math.sqrt)\n",
                &["pandas/apply-math-function", "numpy/numpy-import-alias"],
                true,
                "match.sqrt(",
                "np.sqrt(",
            ),
            (
                "import scipy\ndef f():\n    import \u{ff4e}umpy as numpy\n    return scipy.array([1])\n",
                &["scipy/removed-in-scipy", "numpy/numpy-import-alias"],
                false,
                "numpy.array(",
                "return np.array([1])",
            ),
        ];
        for &(src, rules, unsafe_fixes, forbidden_p1, expected_p2) in two_pass_cases {
            let (after1, _) = apply_fixes(src, &check_rules(src, rules), unsafe_fixes);
            assert!(!after1.contains(forbidden_p1), "{after1}");
            let (after2, _) = apply_fixes(&after1, &check_rules(&after1, rules), unsafe_fixes);
            assert!(after2.contains(expected_p2), "{after2}");
        }
    }

    #[test]
    fn concurrent_renames_respect_filtering_and_use_one_namespace() {
        use crate::registry::{RuleSet, Severity};
        use crate::{CheckOptions, check_source_with_options};
        use std::path::Path;

        for (src, selectors, expected) in [
            (
                "import scipy\nimport numpy as onp\nx = scipy.array([1])\ny = onp.arange(3)\n",
                ["scipy/removed-in-scipy", "numpy/numpy-import-alias"],
                "import scipy\nimport numpy as np\nx = np.array([1])\ny = np.arange(3)\n",
            ),
            (
                "import ｎumpy as numpy\nimport math\nx = map(math.sqrt, values)\n",
                ["numpy/per-value-comprehension", "numpy/numpy-import-alias"],
                "import ｎumpy as np\nimport math\nx = np.sqrt(np.asarray(values))\n",
            ),
            (
                "import pandas as p\nimport numpy as np\nx = np.arange(10) == np.nan\n",
                ["pandas/compare-to-missing", "python/import-alias"],
                "import pandas as p\nimport numpy as np\nx = p.isna(np.arange(10))\n",
            ),
            (
                "import numpy as np\nx = np.arange(10) == np.nan\nimport pandas as p\n",
                ["pandas/compare-to-missing", "python/import-alias"],
                "import numpy as np\nimport pandas as pd\nx = pd.isna(np.arange(10))\nimport pandas as p\n",
            ),
        ] {
            let options = CheckOptions {
                rule_set: RuleSet::from_selectors(&selectors.map(str::to_owned), &[])
                    .expect("valid rules"),
                min_severity: Severity::Warning,
                fix: true,
                unsafe_fixes: true,
                ..CheckOptions::default()
            };
            let result = check_source_with_options(src, Path::new("example.py"), &options);
            assert_eq!(result.fixed_source.expect("expected a fix"), expected);
        }
    }

    #[test]
    fn safe_numpy_insertion_survives_an_unsafe_alias_rename() {
        use crate::{CheckOptions, check_source_with_options};
        use std::path::Path;

        let src = "import numpy as onp\nfrom sklearn.linear_model import LogisticRegression\nm = LogisticRegression(penalty=None)\n";
        let options = CheckOptions {
            rule_set: crate::registry::RuleSet::from_selectors(
                &["sklearn".to_owned(), "numpy/numpy-import-alias".to_owned()],
                &[],
            )
            .expect("valid selectors"),
            fix: true,
            unsafe_fixes: true,
            ..CheckOptions::default()
        };
        let result = check_source_with_options(src, Path::new("example.py"), &options);
        let fixed = result.fixed_source.expect("expected a fix");
        assert_eq!(fixed.matches("import numpy as np").count(), 1, "{fixed}");
        assert!(fixed.contains("LogisticRegression(C=np.inf)"), "{fixed}");
        assert!(!fixed.contains("import numpy as onp"));
    }

    #[test]
    fn apply_condition_requires_a_live_numpy_import() {
        for src in [
            "import pandas as p\ndef f(df):\n    y = df['x'].map(lambda v: 1 if v > 0 else 0)\n    import numpy as np\n    return y\n",
            "import pandas as p\nif flag: from numpy import where as w\ny = df['x'].map(lambda v: 1 if v > 0 else 0)\n",
        ] {
            let diags = check_rules(src, &["pandas/apply-condition", "python/import-alias"]);
            let finding = diags
                .iter()
                .find(|d| d.rule.id == "pandas/apply-condition")
                .expect("expected a finding");
            assert!(finding.fix.is_none(), "{src}");
        }
    }

    #[test]
    fn alias_renames_respect_normalized_deletions() {
        for src in [
            "def f(ｍath, x):\n    import math as m\n    del (ｍath, x)\n    return m.sqrt(1)\n",
            "def f(ｎp, x):\n    import numpy as onp\n    del [x, [ｎp]]\n    return onp.pi\n",
            "import math as m\ndef f(ｍath, x):\n    del (ｍath, x)\n    return m.sqrt(1)\n",
        ] {
            let diags = check_rules(src, &["python/import-alias", "numpy/numpy-import-alias"]);
            assert_eq!(diags.len(), 1, "{src}");
            assert!(diags[0].fix.is_none(), "{src}");
        }
    }

    #[test]
    fn annotation_only_local_does_not_leave_a_stale_numpy_alias() {
        let src = "import pandas as pd\nimport math\ndef f(df):\n    ｎp: int\n    import numpy as num\n    return df['x'].map(math.sqrt)\n";
        let diags = check_rules(
            src,
            &["pandas/apply-math-function", "numpy/numpy-import-alias"],
        );
        let (fixed, _) = crate::diagnostic::apply_fixes(src, &diags, true);
        assert_eq!(fixed, src.replace("as num", "as np"));
    }

    #[test]
    fn safe_imports_survive_ineligible_or_unsafe_private_renames() {
        for statement in [
            "if cond: _np = 1",
            "_np, b = 1, 2",
            "_np = TypeVar('T')",
            "_np = b = 1",
        ] {
            let src = format!("import scipy\n{statement}\nx = scipy.array([1])\n");
            let diags = check_rules(
                &src,
                &["scipy/removed-in-scipy", "python/module-private-name"],
            );
            let (fixed, _) = crate::diagnostic::apply_fixes(&src, &diags, false);
            assert!(fixed.contains("x = np.array([1])"), "{fixed}");
        }
    }

    #[test]
    fn resolve_or_import_guards_pep695_type_params() {
        use crate::diagnostic::apply_fixes;

        // PEP 695 type parameters shadow `np` in function/class bodies and type alias values.
        let fn_type_param = "\
import scipy

def f[np]():
    return scipy.array([1])

import numpy
result = f()
";
        let diags_tp = check_single_rule(fn_type_param, "scipy/removed-in-scipy");
        assert_eq!(diags_tp.len(), 1);
        assert!(diags_tp[0].fix.is_none());

        let class_type_param_reuse = "\
import numpy as np
import scipy

class Box[np]:
    def make(self):
        return scipy.array([1])
";
        let diags_cls_tp = check_single_rule(class_type_param_reuse, "scipy/removed-in-scipy");
        assert_eq!(diags_cls_tp.len(), 1);
        assert!(diags_cls_tp[0].fix.is_none());

        let type_alias_tp = "\
import numpy as np
import scipy

type T[np] = scipy.array([1])
";
        let diags_alias_tp = check_single_rule(type_alias_tp, "scipy/removed-in-scipy");
        assert_eq!(diags_alias_tp.len(), 1);
        assert!(diags_alias_tp[0].fix.is_none());

        // Decorators and parameter defaults evaluate in the enclosing scope, outside `[np]`.
        let fn_default_outside_tp = "\
import numpy as np
import scipy

def f[np](arg=scipy.array([1])):
    return arg
";
        let diags_default = check_single_rule(fn_default_outside_tp, "scipy/removed-in-scipy");
        assert_eq!(diags_default.len(), 1);
        let (fixed_def, applied_def) = apply_fixes(fn_default_outside_tp, &diags_default, false);
        assert_eq!(applied_def, 1);
        assert!(fixed_def.contains("arg=np.array([1])"), "{fixed_def}");

        let cls_decorator_outside_tp = "\
import numpy as np
import scipy

@dec(scipy.array([1]))
class Box[np]:
    pass
";
        let diags_dec = check_single_rule(cls_decorator_outside_tp, "scipy/removed-in-scipy");
        assert_eq!(diags_dec.len(), 1);
        let (fixed_dec, applied_dec) = apply_fixes(cls_decorator_outside_tp, &diags_dec, false);
        assert_eq!(applied_dec, 1);
        assert!(fixed_dec.contains("@dec(np.array([1]))"), "{fixed_dec}");

        // Decorated generic class base evaluates inside `[np]`; pandas must use expression offset
        // so the `@dec` start offset does not exempt the class base.
        let decorated_cls_base_pandas = "\
import pandas as pd
import math

@dec
class C[np](choose(df[\"x\"].map(math.sqrt))):
    pass
";
        let diags_pd_base =
            check_single_rule(decorated_cls_base_pandas, "pandas/apply-math-function");
        assert_eq!(diags_pd_base.len(), 1);
        assert!(diags_pd_base[0].fix.is_none());

        // Generic function default evaluates outside `[numpy]`; `numpy::imported_as` and
        // `numpy::numpy_fix` must agree on the expression offset and both pick `numpy`.
        let fn_default_numpy = "\
import numpy
import math
values = range(5)

def f[numpy](xs=map(math.sqrt, values)):
    pass
";
        let diags_np_def = check_single_rule(fn_default_numpy, "numpy/per-value-comprehension");
        assert_eq!(diags_np_def.len(), 1);
        let (fixed_np_def, applied_np_def) = apply_fixes(fn_default_numpy, &diags_np_def, true);
        assert_eq!(applied_np_def, 1);
        assert!(
            fixed_np_def.contains("numpy.sqrt(numpy.asarray(values))"),
            "{fixed_np_def}"
        );
    }

    #[test]
    fn resolve_or_import_guards_comprehensions_lambdas_and_generators() {
        // Eager comprehensions inside module/function scopes must not use later imports
        // or extend later `from` imports.
        let comp_later_module =
            "import scipy\ny = [scipy.array(x) for x in [1]]\nimport numpy as np\n";
        let diags_comp = check_single_rule(comp_later_module, "scipy/removed-in-scipy");
        assert_eq!(diags_comp.len(), 1);
        assert!(diags_comp[0].fix.is_none());

        let comp_later_from = "\
import numpy as np
import sklearn

accs = [np.mean(y_true == y_pred) for _ in [1]]

from sklearn.metrics import f1_score
";
        let diags_comp_from = check_single_rule(comp_later_from, "sklearn/manual-accuracy");
        assert_eq!(diags_comp_from.len(), 1);
        assert!(diags_comp_from[0].fix.is_none());

        let fn_comp_later = "\
import scipy
def f():
    y = [scipy.array(x) for x in [1]]
    import numpy as np
    return y, np
";
        let diags_fn_comp = check_single_rule(fn_comp_later, "scipy/removed-in-scipy");
        assert_eq!(diags_fn_comp.len(), 1);
        assert!(diags_fn_comp[0].fix.is_none());

        // Immediately-invoked lambdas before a later import in the enclosing scope must withhold
        // fixes that would read the later binding before it executes.
        let lambda_later_import = "\
import scipy
result = (lambda: scipy.array([1]))()
import numpy as np
";
        let diags_lambda = check_single_rule(lambda_later_import, "scipy/removed-in-scipy");
        assert_eq!(diags_lambda.len(), 1);
        assert!(diags_lambda[0].fix.is_none());

        // A lambda or generator expression inside a function before a local `np` import must
        // also reject falling back to a later module-level `import numpy`.
        let lambda_fn_later_module = "\
import scipy
def f():
    make = lambda: scipy.array([1])
    import numpy as np
    return make()
result = f()
import numpy
";
        let diags_lambda_mod = check_single_rule(lambda_fn_later_module, "scipy/removed-in-scipy");
        assert_eq!(diags_lambda_mod.len(), 1);
        assert!(diags_lambda_mod[0].fix.is_none());

        let gen_fn_later_module = "\
import scipy
def f():
    make = (scipy.array([x]) for x in [1])
    import numpy as np
    return list(make)
result = f()
import numpy
";
        let diags_gen_mod = check_single_rule(gen_fn_later_module, "scipy/removed-in-scipy");
        assert_eq!(diags_gen_mod.len(), 1);
        assert!(diags_gen_mod[0].fix.is_none());
    }

    #[test]
    fn resolve_or_import_guards_unbound_locals_and_wildcards() {
        // Annotation-only locals (`np: object`) make `np` local in Python; both inserting
        // a module-level `np` import and reusing an outer `np` import must be withheld.
        let ann_local = "\
def f():
    import scipy
    np: object
    return scipy.array([1])
";
        let diags_ann = check_single_rule(ann_local, "scipy/removed-in-scipy");
        assert_eq!(diags_ann.len(), 1);
        assert!(diags_ann[0].fix.is_none());

        let ann_shadow_outer = "\
import numpy as np
import scipy

def f():
    np: object
    return scipy.array([1])
";
        let diags_ann_outer = check_single_rule(ann_shadow_outer, "scipy/removed-in-scipy");
        assert_eq!(diags_ann_outer.len(), 1);
        assert!(diags_ann_outer[0].fix.is_none());

        // Deleted locals (`del np`) and exception targets (`except Exception as np:`) also make
        // `np` local in Python even though Ruff marks them unbound.
        let del_local = "\
def f(np):
    import scipy
    del np
    return scipy.array([1])
";
        let diags_del = check_single_rule(del_local, "scipy/removed-in-scipy");
        assert_eq!(diags_del.len(), 1);
        assert!(diags_del[0].fix.is_none());

        let except_local = "\
import scipy

def f():
    try:
        pass
    except ValueError as np:
        pass
    return scipy.array([1])
";
        let diags_exc = check_single_rule(except_local, "scipy/removed-in-scipy");
        assert_eq!(diags_exc.len(), 1);
        assert!(diags_exc[0].fix.is_none());

        // Wildcard imports (even inside `if False:`) still withhold `resolve_or_import` edits.
        let dead_star = "\
if False:
    from unrelated import *

def f():
    import scipy
    return scipy.array([1])
";
        let diags_star = check_single_rule(dead_star, "scipy/removed-in-scipy");
        assert_eq!(diags_star.len(), 1);
        assert!(diags_star[0].fix.is_none());

        // `sklearn::no_penalty` stays `np`-only (via `ModuleAlias`), so a bare later `import numpy`
        // does not divert a function called before it to `C=numpy.inf`.
        let fn_before_bare_numpy = "\
from sklearn.linear_model import LogisticRegression

def build():
    return LogisticRegression(penalty=None)

model = build()
import numpy
";
        let diags_bare = check_single_rule(fn_before_bare_numpy, "sklearn/deprecated-in-sklearn");
        assert_eq!(diags_bare.len(), 1);
        let (fixed_bare, applied_bare) =
            crate::diagnostic::apply_fixes(fn_before_bare_numpy, &diags_bare, true);
        assert_eq!(applied_bare, 1);
        assert!(fixed_bare.contains("import numpy as np"), "{fixed_bare}");
        assert!(fixed_bare.contains("C=np.inf"), "{fixed_bare}");
    }

    #[test]
    fn continuation_partition_point_boundary_behavior() {
        // Exercise the production `continuation_on_range_lines` helper exhaustively across
        // every (start, end) pair in a UTF-8 BOM source with multiple continuations.
        let src = "\u{feff}a = 1 \\\n+ 2\nb = 3\nc = 4 \\\n+ 5\n";
        let parsed = parse_module(src).expect("valid");
        let indexer = ruff_python_index::Indexer::from_tokens(parsed.tokens(), src);
        let locator = ruff_source_file::LineIndex::from_source_text(src);
        let starts = indexer.continuation_line_starts();
        assert_eq!(starts.len(), 2);

        let check_linear = |range: TextRange| -> bool {
            starts.iter().any(|&start| {
                start < range.end()
                    && locator.line_index(start) >= locator.line_index(range.start())
            })
        };

        let len = src.len();
        for s in 0..=len {
            if !src.is_char_boundary(s) {
                continue;
            }
            for e in s..=len {
                if !src.is_char_boundary(e) {
                    continue;
                }
                let range = TextRange::new(
                    TextSize::try_from(s).expect("fits"),
                    TextSize::try_from(e).expect("fits"),
                );
                let start_line_offset = locator.line_start(locator.line_index(range.start()), src);
                assert_eq!(
                    continuation_on_range_lines(starts, range, start_line_offset),
                    check_linear(range),
                    "mismatch at range {s}..{e}"
                );
            }
        }
    }
}
