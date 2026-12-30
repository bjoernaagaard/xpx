use crate::checker::Checker;
use crate::edits::own_line_indentation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::current_suite;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, Stmt, comparable::ComparableExpr, helpers::any_over_expr, token::TokenKind,
};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/predict-and-predict-interval",
    name: "predict-and-predict-interval",
    pack: Pack::Mapie,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Reuse the point predictions returned with intervals or sets.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [rows] = &*call.arguments.args else {
        return;
    };
    let Some(attr) = call.func.as_attribute_expr() else {
        return;
    };
    let stmt = checker.semantic().current_statement();
    if !call.arguments.keywords.is_empty() || value(stmt).is_none() {
        return;
    }
    let Some(block) = current_suite(checker) else {
        return;
    };
    for method in ["predict_interval", "predict_set"] {
        let same = |e: &Expr| {
            let Some(c) = e.as_call_expr() else {
                return false;
            };
            let Some(a) = c.func.as_attribute_expr() else {
                return false;
            };
            a.attr.as_str() == method
                && ComparableExpr::from(&*a.value) == ComparableExpr::from(&*attr.value)
                && c.arguments
                    .args
                    .first()
                    .is_some_and(|x| ComparableExpr::from(x) == ComparableExpr::from(rows))
        };
        let Some(other) = block.iter().find(|s| {
            s.range() != stmt.range() && value(s).is_some_and(|v| any_over_expr(v, same))
        }) else {
            continue;
        };
        let fix = if block.previous_sibling() == Some(other) || block.next_sibling() == Some(other)
        {
            collapse(checker, stmt, other, call, same)
        } else {
            None
        };
        checker.report_full(&RULE,RULE.severity,call.range(),format!("{method} already returns the point predictions. Unpack both results to avoid a second model run."),fix);
    }
}

fn value(stmt: &Stmt) -> Option<&Expr> {
    match stmt {
        Stmt::Expr(e) => Some(&e.value),
        Stmt::Assign(a) => Some(&a.value),
        _ => None,
    }
}

fn collapse(
    checker: &Checker<'_>,
    stmt: &Stmt,
    other: &Stmt,
    call: &ExprCall,
    same: impl Fn(&Expr) -> bool,
) -> Option<Fix> {
    let predict = stmt.as_assign_stmt()?;
    let paired = other.as_assign_stmt()?;
    let ([Expr::Name(name)], [Expr::Tuple(tuple)]) = (&*predict.targets, &*paired.targets) else {
        return None;
    };
    let [Expr::Name(discard), Expr::Name(_)] = &*tuple.elts else {
        return None;
    };
    if discard.id.as_str() != "_"
        || predict.value.range() != call.range()
        || !same(&paired.value)
        || (other.start() > stmt.start()
            && any_over_expr(&paired.value, |e| {
                e.as_name_expr().is_some_and(|n| n.id == name.id)
            }))
    {
        return None;
    }
    own_line_indentation(checker, stmt)?;
    let lines = checker.source().full_lines_range(stmt.range());
    let tail = TextRange::new(stmt.end(), checker.source().line_end(stmt.end()));
    if checker
        .tokens()
        .in_range(stmt.range())
        .iter()
        .any(|t| t.kind() == TokenKind::Comment)
        || checker
            .tokens()
            .in_range(tail)
            .iter()
            .any(|t| !t.kind().is_trivia())
    {
        return None;
    }
    let removal = if checker.slice(tail).trim().is_empty() {
        lines
    } else {
        stmt.range()
    };
    Some(Fix::unsafe_edits(
        Edit::range_deletion(removal),
        [Edit::range_replacement(
            name.id.to_string(),
            discard.range(),
        )],
    ))
}
