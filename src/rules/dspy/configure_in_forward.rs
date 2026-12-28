use std::fmt::Write as _;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::edits::ensure_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::dspy::{can_use_dspy_module, dspy_member};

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

    let block = enclosing_block(checker, stmt)?;
    let idx = block.iter().position(|s| s.range() == stmt.range())?;
    let next_stmt = block.get(idx + 1)?;
    let last_stmt = block.last()?;

    let source = checker.source();
    if !is_standalone_line_stmt(checker, stmt) {
        return None;
    }

    // Avoid quadratic string allocation across repeated configure() calls in one block:
    // emit only the first overlapping block-wrapping fix per pass.
    if block[..idx]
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

fn is_preceding_configure_stmt<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> bool {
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

fn enclosing_block<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> Option<&'a [Stmt]> {
    let target = stmt.range();
    let Some(parent) = checker.semantic().current_statements().nth(1) else {
        return Some(checker.module_body());
    };
    let contains = |body: &[Stmt]| body.iter().any(|s| s.range() == target);
    match parent {
        Stmt::FunctionDef(f) => contains(&f.body).then_some(f.body.as_slice()),
        Stmt::ClassDef(c) => contains(&c.body).then_some(c.body.as_slice()),
        Stmt::With(w) => contains(&w.body).then_some(w.body.as_slice()),
        Stmt::If(s) => {
            if contains(&s.body) {
                return Some(&s.body);
            }
            s.elif_else_clauses
                .iter()
                .find(|c| contains(&c.body))
                .map(|c| c.body.as_slice())
        }
        Stmt::For(s) => {
            if contains(&s.body) {
                Some(&s.body)
            } else if contains(&s.orelse) {
                Some(&s.orelse)
            } else {
                None
            }
        }
        Stmt::While(s) => {
            if contains(&s.body) {
                Some(&s.body)
            } else if contains(&s.orelse) {
                Some(&s.orelse)
            } else {
                None
            }
        }
        Stmt::Try(s) => {
            if contains(&s.body) {
                return Some(&s.body);
            }
            for handler in &s.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                if contains(&h.body) {
                    return Some(&h.body);
                }
            }
            if contains(&s.orelse) {
                return Some(&s.orelse);
            }
            contains(&s.finalbody).then_some(s.finalbody.as_slice())
        }
        Stmt::Match(s) => s
            .cases
            .iter()
            .find(|c| contains(&c.body))
            .map(|c| c.body.as_slice()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use ruff_python_parser::parse_module;
    use ruff_text_size::{TextRange, TextSize};

    use super::continuation_in_range;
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

        // Sweep all (start, end) boundaries across a two-continuation snippet.
        let multi = "a = 1 \\\n+ 2\nb = 3\nc = 4 \\\n+ 5\n";
        let parsed_multi = parse_module(multi).expect("valid python");
        let indexer = ruff_python_index::Indexer::from_tokens(parsed_multi.tokens(), multi);
        let starts = indexer.continuation_line_starts();
        assert_eq!(starts.len(), 2);
        for s in 0..=multi.len() {
            for e in s..=multi.len() {
                let range = TextRange::new(
                    TextSize::try_from(s).expect("fits"),
                    TextSize::try_from(e).expect("fits"),
                );
                let via_linear = starts.iter().any(|&pos| range.contains(pos));
                assert_eq!(
                    continuation_in_range(starts, range),
                    via_linear,
                    "mismatch for {range:?}"
                );
            }
        }
    }
}
