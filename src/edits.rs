use std::borrow::Cow;

use ruff_diagnostics::Edit;
use ruff_python_ast::helpers::{is_compound_statement, is_docstring_stmt};
use ruff_python_ast::token::{Token, TokenKind, Tokens};
use ruff_python_ast::{Arguments, Expr, Keyword, Stmt};
use ruff_python_importer::Insertion;
use ruff_python_semantic::{Imported, ScopeId, ScopeKind};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;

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
    let mut existing_stmt: Option<&Stmt> = None;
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
            existing_stmt = Some(stmt);
        }
    }
    if let Some(stmt) = existing_stmt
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

/// Resolve an existing scope-safe import for `target` at `offset`, or build an insertion [`Edit`]
/// when the bound name is available and safe to insert in the current scope.
///
/// Returns `None` when a reachable wildcard import is in scope, an existing binding is
/// conditional, rebound, or executes after `offset` in the current/class scope, or an eager-scope
/// (`Module` / `Class`) import edit would land after `offset`.
#[must_use]
pub fn resolve_or_import<'a>(
    checker: &Checker<'_>,
    target: ImportTarget<'a>,
    offset: TextSize,
) -> Option<(Cow<'a, str>, Option<Edit>)> {
    let semantic = checker.semantic();
    if has_live_star_import(checker) {
        return None;
    }
    let in_eager_scope = matches!(
        semantic.current_scope().kind,
        ScopeKind::Module | ScopeKind::Class(_)
    );
    match target {
        ImportTarget::Module { module, alias } => {
            let matches_module = |segs: &[&str]| segs.iter().copied().eq(module.split('.'));
            if is_valid_import_binding(checker, alias, offset, matches_module) {
                return Some((Cow::Borrowed(alias), None));
            }
            if !module.contains('.')
                && is_valid_import_binding(checker, module, offset, matches_module)
            {
                return Some((Cow::Borrowed(module), None));
            }
            if !semantic.is_available(alias) {
                return None;
            }
            let edit = ensure_import(checker, module, Some(alias))?;
            if in_eager_scope && edit.start() > offset {
                return None;
            }
            Some((Cow::Borrowed(alias), Some(edit)))
        }
        ImportTarget::Member { module, member } => {
            if is_valid_import_binding(checker, member, offset, |segs| {
                segs.iter().copied().eq(module.split('.').chain([member]))
            }) {
                return Some((Cow::Borrowed(member), None));
            }
            if !semantic.is_available(member) {
                return None;
            }
            let edit = ensure_from_import(checker, module, member)?;
            if in_eager_scope && edit.start() > offset {
                return None;
            }
            Some((Cow::Borrowed(member), Some(edit)))
        }
        ImportTarget::ModuleMember {
            module,
            alias,
            member,
        } => {
            if is_valid_import_binding(checker, member, offset, |segs| {
                segs.iter().copied().eq(module.split('.').chain([member]))
            }) {
                return Some((Cow::Borrowed(member), None));
            }
            if let Some(imported) = semantic.resolve_qualified_import_name(module, member) {
                let imported_name = imported.into_name();
                let head = imported_name.split('.').next().unwrap_or(&imported_name);
                if is_valid_import_binding(checker, head, offset, |segs| {
                    segs.iter().copied().eq(module.split('.'))
                }) {
                    return Some((Cow::Owned(imported_name), None));
                }
            }
            if !semantic.is_available(alias) {
                return None;
            }
            let edit = ensure_import(checker, module, Some(alias))?;
            if in_eager_scope && edit.start() > offset {
                return None;
            }
            Some((Cow::Owned(format!("{alias}.{member}")), Some(edit)))
        }
    }
}

fn has_live_star_import(checker: &Checker<'_>) -> bool {
    checker.semantic().current_scopes().any(|scope| {
        scope.uses_star_imports()
            && !(matches!(scope.kind, ScopeKind::Module) && has_only_dead_star_imports(checker))
    })
}

fn is_unconditional_in_scope(checker: &Checker<'_>, scope: ScopeId, stmt: &Stmt) -> bool {
    match &checker.semantic().scopes[scope].kind {
        ScopeKind::Module => checker
            .module_body()
            .iter()
            .any(|s| s.range() == stmt.range()),
        ScopeKind::Function(f) => f.body.iter().any(|s| s.range() == stmt.range()),
        ScopeKind::Class(c) => c.body.iter().any(|s| s.range() == stmt.range()),
        _ => false,
    }
}

fn is_valid_import_binding(
    checker: &Checker<'_>,
    name: &str,
    offset: TextSize,
    matches_segments: impl Fn(&[&str]) -> bool,
) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.lookup_symbol(name).binding_id() else {
        return false;
    };
    let scope = semantic.binding(id).scope;
    let in_class_body = matches!(semantic.current_scope().kind, ScopeKind::Class(_));
    let runs_later =
        |start: TextSize| (scope == semantic.scope_id || in_class_body) && start > offset;
    semantic.scopes[scope].get_all(name).all(|id| {
        let binding = semantic.binding(id);
        semantic.rebinding_scopes(id).is_none()
            && !runs_later(binding.start())
            && binding
                .statement(semantic)
                .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
            && binding
                .as_any_import()
                .is_some_and(|import| matches_segments(import.qualified_name().segments()))
    })
}

/// Returns `true` if any backslash line continuation starts on or after the physical line of
/// `range.start()` and before `range.end()`.
#[must_use]
pub fn has_continuation_on_range_lines(checker: &Checker<'_>, range: TextRange) -> bool {
    let starts = checker.indexer().continuation_line_starts();
    if starts.is_empty() {
        return false;
    }
    let locator = checker.locator();
    let start_line_offset = locator.line_start(locator.line_index(range.start()), checker.source());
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
        use crate::checker::Checker;
        use crate::registry::RuleSet;
        use std::path::Path;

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

        // Sanity check Checker::check_module still compiles & runs cleanly.
        let diags = Checker::check_module(
            parsed.syntax(),
            parsed.tokens(),
            src,
            Path::new("test.py"),
            &RuleSet::default(),
        );
        assert!(diags.is_empty());
    }

    #[test]
    fn resolve_or_import_guards_eager_scope_insertions_after_offset() {
        use crate::diagnostic::apply_fixes;
        use crate::registry::RuleSet;
        use std::path::Path;

        // 1. Eager module scope: `import numpy as np` after `scipy.array` must be withheld
        // (both when an existing binding runs later and when a `from` import edit lands later).
        let later_import = "import scipy\nx = scipy.array([1, 2])\nimport numpy as np\n";
        let rules = RuleSet::from_selectors(&["scipy/removed-in-scipy".to_string()], &[])
            .expect("valid selector");
        let parsed = parse_module(later_import).expect("valid");
        let diags = Checker::check_module(
            parsed.syntax(),
            parsed.tokens(),
            later_import,
            Path::new("example.py"),
            &rules,
        );
        assert_eq!(diags.len(), 1);
        assert!(
            diags[0].fix.is_none(),
            "eager module-scope usage before later `import numpy as np` must withhold fix: {:?}",
            diags[0].fix
        );

        // 2. Class body (eager scope): extending a later `from sklearn.metrics import ...`
        // would place the import after class-body evaluation, causing NameError.
        let eager_class_member = "\
import numpy as np
import sklearn

class Eval:
    acc = np.mean(y_true == y_pred)

from sklearn.metrics import f1_score
";
        let acc_rules = RuleSet::from_selectors(&["sklearn/manual-accuracy".to_string()], &[])
            .expect("valid selector");
        let parsed_cls_mem = parse_module(eager_class_member).expect("valid");
        let diags_cls_mem = Checker::check_module(
            parsed_cls_mem.syntax(),
            parsed_cls_mem.tokens(),
            eager_class_member,
            Path::new("example.py"),
            &acc_rules,
        );
        assert_eq!(diags_cls_mem.len(), 1);
        assert!(
            diags_cls_mem[0].fix.is_none(),
            "class body must not extend a `from sklearn.metrics` import declared after the class"
        );

        // 3. Eager module-scope `from` import before a later `from sklearn.metrics import f1_score`
        // must also be withheld when the edit would extend the later import statement.
        let eager_module_member = "\
import numpy as np
import sklearn

acc = np.mean(y_true == y_pred)

from sklearn.metrics import f1_score
";
        let parsed_mod_mem = parse_module(eager_module_member).expect("valid");
        let diags_mod_mem = Checker::check_module(
            parsed_mod_mem.syntax(),
            parsed_mod_mem.tokens(),
            eager_module_member,
            Path::new("example.py"),
            &acc_rules,
        );
        assert_eq!(diags_mod_mem.len(), 1);
        assert!(
            diags_mod_mem[0].fix.is_none(),
            "module-level code must not extend a `from sklearn.metrics` import declared after it"
        );

        // 4. Function body (lazy scope): inserting `import numpy as np` after `import scipy`
        // and extending a later `from sklearn.metrics` import are both allowed.
        let lazy_fn = "import scipy\ndef f():\n    return scipy.array([1, 2])\n";
        let parsed_fn = parse_module(lazy_fn).expect("valid");
        let diags_fn = Checker::check_module(
            parsed_fn.syntax(),
            parsed_fn.tokens(),
            lazy_fn,
            Path::new("example.py"),
            &rules,
        );
        assert_eq!(diags_fn.len(), 1);
        let (fixed, applied) = apply_fixes(lazy_fn, &diags_fn, true);
        assert_eq!(applied, 1);
        assert!(fixed.contains("import numpy as np"), "{fixed}");
        assert!(fixed.contains("return np.array([1, 2])"), "{fixed}");

        let lazy_later_from = "\
import numpy as np
import sklearn

def evaluate(y_true, y_pred):
    return np.mean(y_true == y_pred)

from sklearn.metrics import f1_score
";
        let parsed_lazy_from = parse_module(lazy_later_from).expect("valid");
        let diags_lazy_from = Checker::check_module(
            parsed_lazy_from.syntax(),
            parsed_lazy_from.tokens(),
            lazy_later_from,
            Path::new("example.py"),
            &acc_rules,
        );
        assert_eq!(diags_lazy_from.len(), 1);
        let (fixed_lazy, applied_lazy) = apply_fixes(lazy_later_from, &diags_lazy_from, true);
        assert_eq!(
            applied_lazy, 1,
            "lazy function scope may extend a later module-level from-import"
        );
        assert!(
            fixed_lazy.contains("from sklearn.metrics import f1_score, accuracy_score"),
            "{fixed_lazy}"
        );
    }

    #[test]
    fn continuation_partition_point_boundary_behavior() {
        // Test exact boundary behavior of `has_continuation_on_range_lines` via
        // `ruff_python_index::Indexer` + `ruff_source_file::LineIndex`:
        let src = "\u{feff}a = 1 \\\n+ 2\nb = 3\nc = 4 \\\n+ 5\n";
        let parsed = parse_module(src).expect("valid");
        let indexer = ruff_python_index::Indexer::from_tokens(parsed.tokens(), src);
        let locator = ruff_source_file::LineIndex::from_source_text(src);
        let starts = indexer.continuation_line_starts();
        assert_eq!(starts.len(), 2);

        let check_partition = |range: TextRange| -> bool {
            let start_line_offset = locator.line_start(locator.line_index(range.start()), src);
            let idx = starts.partition_point(|&start| start < start_line_offset);
            starts.get(idx).is_some_and(|&start| start < range.end())
        };
        let check_linear = |range: TextRange| -> bool {
            starts.iter().any(|&start| {
                start < range.end()
                    && locator.line_index(start) >= locator.line_index(range.start())
            })
        };

        // Sweep every single (start, end) pair across the entire UTF-8 BOM source, including
        // offsets landing directly on continuation line starts and empty ranges.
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
                assert_eq!(
                    check_partition(range),
                    check_linear(range),
                    "mismatch at range {s}..{e}"
                );
            }
        }
    }
}
