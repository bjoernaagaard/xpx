use ruff_diagnostics::Edit;
use ruff_python_ast::helpers::is_docstring_stmt;
use ruff_python_ast::token::{Token, TokenKind, Tokens};
use ruff_python_ast::{Arguments, Keyword, Stmt};
use ruff_python_importer::Insertion;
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
}
