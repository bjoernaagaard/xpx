use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::traversal::{self, EnclosingSuite};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::{Ranged, TextRange};

use super::{function_name, is_binner_ctor};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optbinning/binning-before-split",
    name: "binning-before-split",
    pack: Pack::Optbinning,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit optbinning transformers only on training data after train_test_split.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if !matches!(attr.attr.as_str(), "fit" | "fit_transform") {
        return;
    }
    let Some(x_expr) = call.arguments.find_positional(0) else {
        return;
    };
    let Some(y_expr) = call.arguments.find_positional(1) else {
        return;
    };
    if x_expr.is_starred_expr() || y_expr.is_starred_expr() || y_expr.is_none_literal_expr() {
        return;
    }
    if !is_optbinning_binner(checker, &attr.value) {
        return;
    }

    let b = checker.slice(&*attr.value);
    if let Some(stmt) = enclosing_fit_stmt(checker, call) {
        let suite = match checker.semantic().current_statement_parent() {
            Some(parent) => traversal::suite(stmt, parent),
            None => EnclosingSuite::new(checker.module_body(), stmt.into()),
        };
        if let Some(suite) = suite
            && contains_split_in_scope(suite.next_siblings())
        {
            let fix = suite
                .next_sibling()
                .and_then(|next| move_fit_after_split(checker, stmt, next, x_expr, y_expr));
            checker.report_full(
                &RULE,
                RULE.severity,
                call.range(),
                format!(
                    "Supervised optbinning ({b}) learns cutpoints and WoE/mean encodings from the target on every row before train_test_split, leaking holdout label distributions into bin edges. Split first, fit on training rows only, and call transform on validation or test rows."
                ),
                fix,
            );
            return;
        }
    }

    if let Expr::Name(x_name) = x_expr
        && is_test_or_holdout_name(x_name.id.as_str())
    {
        let x = x_name.id.as_str();
        checker.report(
            &RULE,
            call.range(),
            format!(
                "Fitting optbinning ({b}) on test or holdout rows ({x}) leaks evaluation labels into bin edges and WoE/mean encodings. Fit on training rows and call transform on {x} instead."
            ),
        );
    }
}

fn contains_split_in_scope(stmts: &[Stmt]) -> bool {
    struct ScopeSplitFinder {
        found: bool,
    }

    impl<'a> Visitor<'a> for ScopeSplitFinder {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                return;
            }
            visitor::walk_stmt(self, stmt);
        }

        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found || matches!(expr, Expr::Lambda(_)) {
                return;
            }
            if let Expr::Call(c) = expr
                && function_name(&c.func) == Some("train_test_split")
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }

    let mut finder = ScopeSplitFinder { found: false };
    finder.visit_body(stmts);
    finder.found
}

fn is_optbinning_binner<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_binner_ctor(checker, expr)
        || checker.all_assignments_match(expr, |rhs| is_binner_ctor(checker, rhs))
}

fn enclosing_fit_stmt<'a>(checker: &Checker<'a>, call: &ExprCall) -> Option<&'a Stmt> {
    let stmt = checker.semantic().current_statement();
    match stmt {
        Stmt::Expr(expr_stmt) if expr_stmt.value.range() == call.range() => Some(stmt),
        Stmt::Assign(assign) if assign.value.range() == call.range() => Some(stmt),
        Stmt::AnnAssign(ann)
            if ann
                .value
                .as_deref()
                .is_some_and(|v| v.range() == call.range()) =>
        {
            Some(stmt)
        }
        _ => None,
    }
}

fn move_fit_after_split(
    checker: &Checker<'_>,
    stmt: &Stmt,
    next: &Stmt,
    x_expr: &Expr,
    y_expr: &Expr,
) -> Option<Fix> {
    let indent = indentation_at_offset(stmt.start(), checker.source())?;
    if indentation_at_offset(next.start(), checker.source())? != indent {
        return None;
    }
    if checker.indexer().comment_ranges().intersects(stmt.range()) {
        return None;
    }
    let Stmt::Assign(split_assign) = next else {
        return None;
    };
    let [Expr::Tuple(targets)] = split_assign.targets.as_slice() else {
        return None;
    };
    let [x_train, _, y_train, _] = targets.elts.as_slice() else {
        return None;
    };
    if !targets.elts.iter().all(Expr::is_name_expr) {
        return None;
    }
    let Expr::Call(split_call) = split_assign.value.as_ref() else {
        return None;
    };
    if function_name(&split_call.func) != Some("train_test_split") {
        return None;
    }
    let split_x = split_call.arguments.find_positional(0)?;
    let split_y = split_call.arguments.find_positional(1)?;
    if !x_expr.is_name_expr()
        || !y_expr.is_name_expr()
        || checker.slice(split_x) != checker.slice(x_expr)
        || checker.slice(split_y) != checker.slice(y_expr)
    {
        return None;
    }

    let x_tr = checker.slice(x_train);
    let y_tr = checker.slice(y_train);
    let prefix = &checker.source()[usize::from(stmt.start())..usize::from(x_expr.start())];
    let between = &checker.source()[usize::from(x_expr.end())..usize::from(y_expr.start())];
    let suffix = &checker.source()[usize::from(y_expr.end())..usize::from(stmt.end())];
    let moved_stmt = format!("{prefix}{x_tr}{between}{y_tr}{suffix}");
    let nl = checker.stylist().line_ending().as_str();

    let removal_range = removal_span(checker, stmt, next)?;
    Some(Fix::unsafe_edits(
        Edit::range_deletion(removal_range),
        [Edit::insertion(
            format!("{nl}{indent}{moved_stmt}"),
            next.end(),
        )],
    ))
}

fn removal_span(checker: &Checker<'_>, stmt: &Stmt, next: &Stmt) -> Option<TextRange> {
    let full = TextRange::new(stmt.start(), next.start());
    let comments = checker.indexer().comment_ranges().comments_in_range(full);
    match comments {
        [] => Some(full),
        [comment]
            if checker.locator().line_index(comment.start())
                == checker.locator().line_index(stmt.end()) =>
        {
            Some(TextRange::new(stmt.start(), comment.start()))
        }
        _ => None,
    }
}

fn is_test_or_holdout_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("train")
        || lower.contains("trn")
        || lower.contains("fit")
        || lower.contains("val")
        || lower.contains("dev")
    {
        return false;
    }
    if lower.starts_with("xtest") || lower.starts_with("x_test") {
        return true;
    }
    lower
        .split('_')
        .any(|part| matches!(part, "test" | "holdout"))
}
