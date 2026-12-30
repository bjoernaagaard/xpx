use std::fmt::Write as _;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::edits::ensure_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::dspy::{can_use_dspy_module, dspy_member};
use crate::rules::{current_suite, previous_siblings};

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/configure-in-forward",
    name: "configure-in-forward",
    pack: Pack::Dspy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid calling `dspy.configure(...)` inside `forward()`; use `with dspy.context(...):`.",
};

const MESSAGE: &str = "dspy.configure(...) mutates global settings and fails across threads inside forward(). Use 'with dspy.context(...):' instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !is_inside_forward(checker) {
        return;
    }

    if let Some(fix) = build_context_fix(checker, call) {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn is_inside_forward(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_statements()
        .any(|stmt| matches!(stmt, Stmt::FunctionDef(func) if func.name.as_str() == "forward"))
}

fn build_context_fix<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Fix> {
    let stmt = checker.semantic().current_statement();
    let Stmt::Expr(expr_stmt) = stmt else {
        return None;
    };
    if expr_stmt.value.range() != call.range() {
        return None;
    }

    let suite = current_suite(checker)?;
    let next_stmt = suite.next_sibling()?;
    let last_stmt = suite.last()?;

    let source = checker.source();
    if !is_standalone_line_stmt(checker, stmt) {
        return None;
    }

    // Avoid quadratic string allocation across repeated configure() calls in one block:
    // emit only the first overlapping block-wrapping fix per pass.
    if previous_siblings(&suite)
        .iter()
        .any(|prev| is_preceding_configure_stmt(checker, prev))
    {
        return None;
    }

    let tail_range = TextRange::new(next_stmt.start(), last_stmt.end());
    if has_unsafe_indent_tokens(checker, tail_range) {
        return None;
    }

    let (context_callee, import_edit) = match call.func.as_ref() {
        Expr::Attribute(attr) => (
            format!("{}.context", checker.slice(attr.value.as_ref())),
            None,
        ),
        Expr::Name(_) => {
            if !can_use_dspy_module(checker) {
                return None;
            }
            (
                "dspy.context".to_string(),
                ensure_import(checker, "dspy", None),
            )
        }
        _ => return None,
    };

    let after_stmt = &source[usize::from(stmt.end())..usize::from(last_stmt.end())];
    let nl_rel = after_stmt.find('\n')?;
    let rest_of_stmt_line = &after_stmt[..=nl_rel];
    let following_lines = &after_stmt[nl_rel + 1..];

    let indent = checker.stylist().indentation().as_str();
    let mut replacement = String::with_capacity(after_stmt.len() + 64);
    let _ = write!(
        replacement,
        "with {context_callee}{}:{}",
        checker.slice(&call.arguments),
        rest_of_stmt_line
    );
    for line in following_lines.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']).is_empty() {
            replacement.push_str(line);
        } else {
            replacement.push_str(indent);
            replacement.push_str(line);
        }
    }

    let wrap_edit =
        Edit::range_replacement(replacement, TextRange::new(stmt.start(), last_stmt.end()));
    Some(match import_edit {
        Some(imp) => Fix::unsafe_edits(wrap_edit, [imp]),
        None => Fix::unsafe_edit(wrap_edit),
    })
}

fn is_preceding_configure_stmt(checker: &Checker<'_>, stmt: &Stmt) -> bool {
    let Stmt::Expr(expr_stmt) = stmt else {
        return false;
    };
    let Expr::Call(prev_call) = expr_stmt.value.as_ref() else {
        return false;
    };
    dspy_member(checker, &prev_call.func) == Some("configure")
        && is_standalone_line_stmt(checker, stmt)
}

fn is_standalone_line_stmt(checker: &Checker<'_>, stmt: &Stmt) -> bool {
    let source = checker.source();
    let stmt_start = usize::from(stmt.start());
    let line_start = source[..stmt_start].rfind('\n').map_or(0, |pos| pos + 1);
    if !source[line_start..stmt_start]
        .chars()
        .all(|c| c == ' ' || c == '\t')
    {
        return false;
    }
    let after_tokens = checker.tokens().after(stmt.end());
    !matches!(
        after_tokens
            .first()
            .map(ruff_python_ast::token::Token::kind),
        Some(TokenKind::Semi)
    )
}

fn continuation_in_range(starts: &[TextSize], range: TextRange) -> bool {
    let idx = starts.partition_point(|&pos| pos < range.start());
    starts.get(idx).is_some_and(|&pos| range.contains(pos))
}

fn has_unsafe_indent_tokens(checker: &Checker<'_>, range: TextRange) -> bool {
    if continuation_in_range(checker.indexer().continuation_line_starts(), range) {
        return true;
    }
    checker.tokens().in_range(range).iter().any(|token| {
        matches!(
            token.kind(),
            TokenKind::String | TokenKind::FStringMiddle | TokenKind::TStringMiddle
        ) && checker.slice(token.range()).contains('\n')
    })
}

#[cfg(test)]
mod tests {
    use ruff_python_parser::parse_module;

    use crate::checker::Checker;
    use crate::registry::RuleSet;
    use std::path::Path;

    #[test]
    fn continuation_partition_point_withholds_wrap_when_tail_contains_continuation() {
        let src = "\
import dspy

class MyMod(dspy.Module):
    def forward(self, x):
        dspy.configure(lm=x)
        y = x
        return \\
            y
";
        let rules = RuleSet::from_selectors(&["dspy/configure-in-forward".to_string()], &[])
            .expect("valid selector");
        let parsed = parse_module(src).expect("valid python");
        let diags = Checker::check_module(
            parsed.syntax(),
            parsed.tokens(),
            src,
            Path::new("example.py"),
            &rules,
        );
        assert_eq!(diags.len(), 1);
        assert!(
            diags[0].fix.is_none(),
            "backslash continuation inside tail range must withhold block-wrapping fix"
        );

        // A backslash continuation strictly before `dspy.configure` must not withhold the wrap.
        let before_src = "\
import dspy

class MyMod(dspy.Module):
    def forward(self, x):
        pre = (
            x \\
            or None
        )
        dspy.configure(lm=pre)
        return pre
";
        let parsed_before = parse_module(before_src).expect("valid python");
        let diags_before = Checker::check_module(
            parsed_before.syntax(),
            parsed_before.tokens(),
            before_src,
            Path::new("example.py"),
            &rules,
        );
        assert_eq!(diags_before.len(), 1);
        assert!(
            diags_before[0].fix.is_some(),
            "backslash continuation before configure call must not block fix"
        );
    }
}
